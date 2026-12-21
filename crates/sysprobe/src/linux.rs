//! Linux: /proc and /sys for memory, processors, processes, mounts and interface counters; statvfs for space.

use crate::{Disk, DiskKind, Mem, NetworkData, ProcInfo, ProcessStatus, Ticks};
use std::collections::{HashMap, HashSet};
use std::ffi::{CString, OsString};
use std::fs;
use std::os::raw::{c_char, c_int, c_long};
use std::os::unix::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

pub(crate) const NAME: &str = "Linux";

unsafe extern "C" {
    fn sysconf(name: c_int) -> c_long;
    fn statvfs(path: *const c_char, buf: *mut u64) -> c_int;
    #[link_name = "kill"]
    fn sys_kill(pid: c_int, sig: c_int) -> c_int;
}

const SC_CLK_TCK: c_int = 2;
const SC_PAGESIZE: c_int = 30;

fn clock_ticks() -> u64 {
    static T: OnceLock<u64> = OnceLock::new();
    *T.get_or_init(|| (unsafe { sysconf(SC_CLK_TCK) }).max(1) as u64)
}

fn page_size() -> u64 {
    static P: OnceLock<u64> = OnceLock::new();
    *P.get_or_init(|| (unsafe { sysconf(SC_PAGESIZE) }).max(1) as u64)
}

pub(crate) struct Want {
    pub exe: bool,
    pub cmd: bool,
    pub cwd: bool,
}

pub(crate) fn memory() -> Mem {
    let text = fs::read_to_string("/proc/meminfo").unwrap_or_default();
    let mut values: HashMap<&str, u64> = HashMap::new();
    for line in text.lines() {
        if let Some((k, v)) = line.split_once(':') {
            let kb: u64 = v.split_whitespace().next().and_then(|n| n.parse().ok()).unwrap_or(0);
            values.insert(k.trim(), kb * 1024);
        }
    }
    let get = |k: &str| values.get(k).copied().unwrap_or(0);
    let free = get("MemFree");
    // Kernels before 3.14 lack MemAvailable; free plus page cache is the usual estimate there.
    let available = values.get("MemAvailable").copied().unwrap_or(free + get("Buffers") + get("Cached"));
    Mem { total: get("MemTotal"), available, free, swap_total: get("SwapTotal"), swap_free: get("SwapFree") }
}

pub(crate) fn cpu_ticks() -> (Ticks, Vec<Ticks>) {
    let text = fs::read_to_string("/proc/stat").unwrap_or_default();
    let mut global = Ticks::default();
    let mut each = Vec::new();
    for line in text.lines() {
        let mut parts = line.split_whitespace();
        let Some(label) = parts.next() else { continue };
        if !label.starts_with("cpu") {
            continue;
        }
        let n: Vec<u64> = parts.map(|p| p.parse().unwrap_or(0)).collect();
        // user nice system idle iowait irq softirq steal (guest time is already inside user and nice)
        let total: u64 = n.iter().take(8).sum();
        let idle = n.get(3).copied().unwrap_or(0) + n.get(4).copied().unwrap_or(0);
        let t = Ticks { busy: total.saturating_sub(idle), total };
        if label == "cpu" {
            global = t;
        } else {
            each.push(t);
        }
    }
    (global, each)
}

pub(crate) fn cpu_info() -> Vec<(String, String, String, u64)> {
    let text = fs::read_to_string("/proc/cpuinfo").unwrap_or_default();
    let mut out = Vec::new();
    let (mut brand, mut vendor, mut mhz) = (String::new(), String::new(), 0u64);
    let flush =
        |brand: &mut String, vendor: &mut String, mhz: &mut u64, out: &mut Vec<(String, String, String, u64)>| {
            let i = out.len();
            let freq = fs::read_to_string(format!("/sys/devices/system/cpu/cpu{i}/cpufreq/scaling_cur_freq"))
                .ok()
                .and_then(|s| s.trim().parse::<u64>().ok())
                .map(|khz| khz / 1000)
                .unwrap_or(*mhz);
            out.push((format!("cpu{i}"), std::mem::take(brand), std::mem::take(vendor), freq));
            *mhz = 0;
        };
    let mut in_block = false;
    for line in text.lines() {
        if line.trim().is_empty() {
            if in_block {
                flush(&mut brand, &mut vendor, &mut mhz, &mut out);
                in_block = false;
            }
            continue;
        }
        let Some((k, v)) = line.split_once(':') else { continue };
        let (k, v) = (k.trim(), v.trim());
        match k {
            "processor" => in_block = true,
            "model name" | "Processor" if brand.is_empty() => brand = v.to_string(),
            "vendor_id" | "CPU implementer" if vendor.is_empty() => vendor = v.to_string(),
            "cpu MHz" => mhz = v.parse::<f64>().map_or(0, |f| f as u64),
            _ => {}
        }
    }
    if in_block {
        flush(&mut brand, &mut vendor, &mut mhz, &mut out);
    }
    // Some ARM kernels give the model only once, outside the processor blocks, or not at all.
    let fallback = text
        .lines()
        .find_map(|l| l.strip_prefix("Hardware").and_then(|r| r.split_once(':')).map(|(_, v)| v.trim().to_string()))
        .or_else(|| crate::cpuid_brand().map(|b| b.0))
        .unwrap_or_default();
    for cpu in &mut out {
        if cpu.1.is_empty() {
            cpu.1 = fallback.clone();
        }
    }
    if out.is_empty() {
        let count = std::thread::available_parallelism().map_or(1, |n| n.get());
        out = (0..count).map(|i| (format!("cpu{i}"), fallback.clone(), String::new(), 0)).collect();
    }
    out
}

pub(crate) fn physical_core_count() -> Option<usize> {
    let mut cores = HashSet::new();
    let base = Path::new("/sys/devices/system/cpu");
    for entry in fs::read_dir(base).ok()?.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.strip_prefix("cpu").is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())) {
            continue;
        }
        let topo = entry.path().join("topology");
        let package = fs::read_to_string(topo.join("physical_package_id")).unwrap_or_default();
        let core = fs::read_to_string(topo.join("core_id")).unwrap_or_default();
        cores.insert((package.trim().to_string(), core.trim().to_string()));
    }
    if cores.is_empty() { None } else { Some(cores.len()) }
}

pub(crate) fn boot_time() -> u64 {
    fs::read_to_string("/proc/stat")
        .ok()
        .and_then(|t| t.lines().find_map(|l| l.strip_prefix("btime ").and_then(|v| v.trim().parse().ok())))
        .unwrap_or(0)
}

pub(crate) fn host_name() -> Option<String> {
    fs::read_to_string("/proc/sys/kernel/hostname").ok().map(|s| s.trim().to_string())
}

pub(crate) fn os_version() -> Option<String> {
    let text = fs::read_to_string("/etc/os-release").or_else(|_| fs::read_to_string("/usr/lib/os-release")).ok()?;
    text.lines().find_map(|l| l.strip_prefix("VERSION_ID=")).map(|v| v.trim_matches('"').to_string())
}

pub(crate) fn kernel_version() -> Option<String> {
    fs::read_to_string("/proc/sys/kernel/osrelease").ok().map(|s| s.trim().to_string())
}

pub(crate) fn pids() -> Vec<u32> {
    fs::read_dir("/proc")
        .map(|d| d.flatten().filter_map(|e| e.file_name().to_str()?.parse().ok()).collect())
        .unwrap_or_default()
}

pub(crate) type Table = ();

pub(crate) fn table() -> Table {}

pub(crate) fn process(pid: u32, want: Want, _: &Table) -> Option<ProcInfo> {
    let dir = PathBuf::from(format!("/proc/{pid}"));
    let stat = fs::read_to_string(dir.join("stat")).ok()?;
    let open = stat.find('(')?;
    let close = stat.rfind(')')?;
    let name = OsString::from(&stat[open + 1..close]);
    // Fields after the name, numbered from 3 (state) as in proc(5).
    let rest: Vec<&str> = stat[close + 1..].split_whitespace().collect();
    let field = |n: usize| rest.get(n - 3).and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
    let status = match rest.first().copied().unwrap_or("") {
        "R" => ProcessStatus::Run,
        "S" => ProcessStatus::Sleep,
        "D" => ProcessStatus::UninterruptibleDiskSleep,
        "Z" => ProcessStatus::Zombie,
        "T" => ProcessStatus::Stop,
        "t" => ProcessStatus::Tracing,
        "X" | "x" => ProcessStatus::Dead,
        "K" => ProcessStatus::Wakekill,
        "W" => ProcessStatus::Waking,
        "P" => ProcessStatus::Parked,
        "I" => ProcessStatus::Idle,
        _ => ProcessStatus::Unknown(0),
    };
    let ppid = field(4) as u32;
    let ticks = clock_ticks();
    let mut info = ProcInfo {
        parent: if ppid == 0 { None } else { Some(ppid) },
        name,
        cpu_ms: (field(14) + field(15)) * 1000 / ticks,
        start_time: boot_time() + field(22) / ticks,
        virtual_memory: field(23),
        memory: field(24) * page_size(),
        status,
        ..ProcInfo::default()
    };
    if want.exe {
        info.exe = fs::read_link(dir.join("exe")).ok();
    }
    if want.cmd {
        if let Ok(raw) = fs::read(dir.join("cmdline")) {
            info.cmd =
                raw.split(|b| *b == 0).filter(|s| !s.is_empty()).map(|s| OsString::from_vec(s.to_vec())).collect();
        }
    }
    if want.cwd {
        info.cwd = fs::read_link(dir.join("cwd")).ok();
    }
    Some(info)
}

pub(crate) fn kill(pid: u32) -> bool {
    unsafe { sys_kill(pid as c_int, 9) == 0 }
}

/// File systems that are not storage: kernel views, control files and the like.
const VIRTUAL: &[&str] = &[
    "proc",
    "sysfs",
    "devtmpfs",
    "devpts",
    "cgroup",
    "cgroup2",
    "pstore",
    "securityfs",
    "debugfs",
    "tracefs",
    "mqueue",
    "hugetlbfs",
    "configfs",
    "fusectl",
    "binfmt_misc",
    "autofs",
    "bpf",
    "rpc_pipefs",
    "nsfs",
    "efivarfs",
    "selinuxfs",
    "ramfs",
    "squashfs",
    "rootfs",
];

/// Mount paths in /proc/mounts escape spaces and a few other bytes as octal (`\040`).
fn unescape(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'\\' && i + 3 < b.len() && b[i + 1..i + 4].iter().all(|c| (b'0'..=b'7').contains(c)) {
            out.push((b[i + 1] - b'0') * 64 + (b[i + 2] - b'0') * 8 + (b[i + 3] - b'0'));
            i += 4;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn space(path: &Path) -> Option<(u64, u64)> {
    let c = CString::new(path.as_os_str().as_encoded_bytes()).ok()?;
    // struct statvfs on 64-bit Linux: eleven unsigned longs then six ints; a larger zeroed buffer covers 32-bit too.
    let mut buf = [0u64; 16];
    if unsafe { statvfs(c.as_ptr(), buf.as_mut_ptr()) } != 0 {
        return None;
    }
    #[cfg(target_pointer_width = "64")]
    let (frsize, blocks, bavail) = (buf[1], buf[2], buf[4]);
    #[cfg(target_pointer_width = "32")]
    let (frsize, blocks, bavail) = {
        // 32-bit glibc with 64-bit file offsets: two u32 sizes, then u64 counters.
        let w = |i: usize| (buf[i / 2] >> (32 * (i % 2))) & 0xffff_ffff;
        (w(1), buf[1], buf[3])
    };
    Some((blocks * frsize, bavail * frsize))
}

pub(crate) fn disks() -> Vec<Disk> {
    let text = fs::read_to_string("/proc/mounts").unwrap_or_default();
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for line in text.lines() {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() < 4 {
            continue;
        }
        let (device, mount, fs_type, options) = (unescape(parts[0]), unescape(parts[1]), parts[2], parts[3]);
        if VIRTUAL.contains(&fs_type) || !seen.insert(mount.clone()) {
            continue;
        }
        let Some((total, available)) = space(Path::new(&mount)) else { continue };
        if total == 0 {
            continue;
        }
        let block = device
            .strip_prefix("/dev/")
            .map(|d| d.trim_end_matches(|c: char| c.is_ascii_digit()).trim_end_matches('p').to_string());
        let sys = |file: &str| {
            block
                .as_ref()
                .and_then(|b| fs::read_to_string(format!("/sys/block/{b}/{file}")).ok())
                .map(|s| s.trim().to_string())
        };
        let kind = match sys("queue/rotational").as_deref() {
            Some("1") => DiskKind::HDD,
            Some("0") => DiskKind::SSD,
            _ => DiskKind::Unknown(-1),
        };
        out.push(Disk {
            name: device.into(),
            file_system: fs_type.into(),
            mount_point: PathBuf::from(mount),
            total_space: total,
            available_space: available,
            removable: sys("removable").as_deref() == Some("1"),
            read_only: options.split(',').any(|o| o == "ro"),
            kind,
        });
    }
    out
}

pub(crate) fn networks() -> HashMap<String, NetworkData> {
    let mut map = crate::ifaddrs::interfaces();
    for (name, data) in map.iter_mut() {
        let read = |f: &str| {
            fs::read_to_string(format!("/sys/class/net/{name}/statistics/{f}"))
                .ok()
                .and_then(|s| s.trim().parse().ok())
                .unwrap_or(0)
        };
        data.rx = read("rx_bytes");
        data.tx = read("tx_bytes");
    }
    map
}
