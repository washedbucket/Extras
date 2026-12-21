//! macOS: sysctl for sizes and names, mach host calls for memory and processor ticks, libproc for processes,
//! getfsstat for mounts and getifaddrs (with its if_data counters) for interfaces.

use crate::{Disk, DiskKind, Mem, NetworkData, ProcInfo, ProcessStatus, Ticks};
use std::collections::HashMap;
use std::ffi::{CStr, CString, OsString};
use std::os::raw::{c_char, c_int, c_uint, c_void};
use std::os::unix::ffi::OsStringExt;
use std::path::PathBuf;
use std::sync::OnceLock;

pub(crate) const NAME: &str = "Darwin";

#[repr(C)]
#[derive(Default)]
struct TimebaseInfo {
    numer: u32,
    denom: u32,
}

unsafe extern "C" {
    fn sysctlbyname(
        name: *const c_char,
        old: *mut c_void,
        oldlen: *mut usize,
        new: *const c_void,
        newlen: usize,
    ) -> c_int;
    fn mach_host_self() -> c_uint;
    static mach_task_self_: c_uint;
    fn host_statistics64(host: c_uint, flavor: c_int, info: *mut c_int, count: *mut c_uint) -> c_int;
    fn host_processor_info(
        host: c_uint,
        flavor: c_int,
        count: *mut c_uint,
        info: *mut *mut c_int,
        info_count: *mut c_uint,
    ) -> c_int;
    fn vm_deallocate(task: c_uint, address: usize, size: usize) -> c_int;
    fn mach_timebase_info(info: *mut TimebaseInfo) -> c_int;
    fn proc_listallpids(buffer: *mut c_void, size: c_int) -> c_int;
    fn proc_pidinfo(pid: c_int, flavor: c_int, arg: u64, buffer: *mut c_void, size: c_int) -> c_int;
    fn proc_pidpath(pid: c_int, buffer: *mut c_void, size: u32) -> c_int;
    #[cfg_attr(target_arch = "x86_64", link_name = "getfsstat$INODE64")]
    fn getfsstat(buf: *mut StatFs, size: c_int, flags: c_int) -> c_int;
    #[link_name = "kill"]
    fn sys_kill(pid: c_int, sig: c_int) -> c_int;
}

pub(crate) struct Want {
    pub exe: bool,
    pub cmd: bool,
    pub cwd: bool,
}

fn sysctl_raw(name: &str, out: &mut [u8]) -> Option<usize> {
    let c = CString::new(name).ok()?;
    let mut len = out.len();
    let r = unsafe { sysctlbyname(c.as_ptr(), out.as_mut_ptr().cast(), &mut len, std::ptr::null(), 0) };
    if r == 0 { Some(len) } else { None }
}

fn sysctl_u64(name: &str) -> Option<u64> {
    let mut b = [0u8; 8];
    let n = sysctl_raw(name, &mut b)?;
    Some(match n {
        4 => u32::from_ne_bytes([b[0], b[1], b[2], b[3]]) as u64,
        8 => u64::from_ne_bytes(b),
        _ => return None,
    })
}

fn sysctl_string(name: &str) -> Option<String> {
    let mut b = vec![0u8; 256];
    let n = sysctl_raw(name, &mut b)?;
    b.truncate(n);
    while b.last() == Some(&0) {
        b.pop();
    }
    Some(String::from_utf8_lossy(&b).into_owned())
}

fn page_size() -> u64 {
    sysctl_u64("hw.pagesize").unwrap_or(4096)
}

pub(crate) fn memory() -> Mem {
    let total = sysctl_u64("hw.memsize").unwrap_or(0);
    // vm_statistics64 is 38 32-bit words; the counts used here sit at fixed word positions.
    let mut v = [0u32; 38];
    let mut count = v.len() as c_uint;
    let ok = unsafe { host_statistics64(mach_host_self(), 4, v.as_mut_ptr().cast(), &mut count) } == 0;
    let page = page_size();
    let (free, available) = if ok {
        let (free, wired, purgeable, compressor, internal) =
            (v[0] as u64, v[3] as u64, v[22] as u64, v[32] as u64, v[35] as u64);
        // Activity Monitor's "memory used": app memory (internal minus purgeable) plus wired plus compressed.
        let used = (internal.saturating_sub(purgeable) + wired + compressor) * page;
        (free * page, total.saturating_sub(used))
    } else {
        (0, 0)
    };
    // xsw_usage: total, available, used (u64 each), then the page size and a flag.
    let mut swap = [0u8; 32];
    let (swap_total, swap_free) = match sysctl_raw("vm.swapusage", &mut swap) {
        Some(n) if n >= 16 => {
            (u64::from_ne_bytes(swap[0..8].try_into().unwrap()), u64::from_ne_bytes(swap[8..16].try_into().unwrap()))
        }
        _ => (0, 0),
    };
    Mem { total, available, free, swap_total, swap_free }
}

pub(crate) fn cpu_ticks() -> (Ticks, Vec<Ticks>) {
    let mut count: c_uint = 0;
    let mut info: *mut c_int = std::ptr::null_mut();
    let mut info_count: c_uint = 0;
    if unsafe { host_processor_info(mach_host_self(), 2, &mut count, &mut info, &mut info_count) } != 0
        || info.is_null()
    {
        return (Ticks::default(), Vec::new());
    }
    let words = unsafe { std::slice::from_raw_parts(info as *const u32, info_count as usize) };
    let mut global = Ticks::default();
    let mut each = Vec::new();
    // Per processor: user, system, idle, nice ticks.
    for c in words.chunks_exact(4).take(count as usize) {
        let total = c.iter().map(|&x| x as u64).sum::<u64>();
        let t = Ticks { busy: total - c[2] as u64, total };
        global.busy += t.busy;
        global.total += t.total;
        each.push(t);
    }
    unsafe { vm_deallocate(mach_task_self_, info as usize, info_count as usize * 4) };
    (global, each)
}

pub(crate) fn cpu_info() -> Vec<(String, String, String, u64)> {
    let brand = sysctl_string("machdep.cpu.brand_string").unwrap_or_default();
    let vendor = sysctl_string("machdep.cpu.vendor")
        .unwrap_or_else(|| if cfg!(target_arch = "aarch64") { "Apple".into() } else { String::new() });
    // Apple silicon does not report a clock; Intel Macs do.
    let mhz = sysctl_u64("hw.cpufrequency").map_or(0, |hz| hz / 1_000_000);
    let count = sysctl_u64("hw.logicalcpu")
        .map_or_else(|| std::thread::available_parallelism().map_or(1, |n| n.get()), |n| n as usize);
    (0..count).map(|i| (format!("{}", i + 1), brand.clone(), vendor.clone(), mhz)).collect()
}

pub(crate) fn physical_core_count() -> Option<usize> {
    sysctl_u64("hw.physicalcpu").map(|n| n as usize)
}

pub(crate) fn boot_time() -> u64 {
    let mut tv = [0u8; 16];
    sysctl_raw("kern.boottime", &mut tv).map_or(0, |_| i64::from_ne_bytes(tv[0..8].try_into().unwrap()).max(0) as u64)
}

pub(crate) fn host_name() -> Option<String> {
    sysctl_string("kern.hostname")
}

pub(crate) fn os_version() -> Option<String> {
    sysctl_string("kern.osproductversion")
}

pub(crate) fn kernel_version() -> Option<String> {
    sysctl_string("kern.osrelease")
}

pub(crate) fn pids() -> Vec<u32> {
    let n = unsafe { proc_listallpids(std::ptr::null_mut(), 0) };
    if n <= 0 {
        return Vec::new();
    }
    let mut buf = vec![0 as c_int; n as usize + 64];
    let got = unsafe { proc_listallpids(buf.as_mut_ptr().cast(), (buf.len() * 4) as c_int) };
    buf.truncate(got.max(0) as usize);
    buf.into_iter().filter(|p| *p > 0).map(|p| p as u32).collect()
}

fn timebase() -> (u64, u64) {
    static T: OnceLock<(u64, u64)> = OnceLock::new();
    *T.get_or_init(|| {
        let mut i = TimebaseInfo::default();
        unsafe { mach_timebase_info(&mut i) };
        if i.denom == 0 { (1, 1) } else { (i.numer as u64, i.denom as u64) }
    })
}

pub(crate) type Table = ();

pub(crate) fn table() -> Table {}

pub(crate) fn process(pid: u32, want: Want, _: &Table) -> Option<ProcInfo> {
    // proc_taskallinfo: proc_bsdinfo (136 bytes) then proc_taskinfo (96 bytes).
    let mut buf = [0u64; 29];
    let n = unsafe { proc_pidinfo(pid as c_int, 2, 0, buf.as_mut_ptr().cast(), 232) };
    let bytes: &[u8] = unsafe { std::slice::from_raw_parts(buf.as_ptr().cast(), 232) };
    let u32_at = |o: usize| u32::from_ne_bytes(bytes[o..o + 4].try_into().unwrap());
    let u64_at = |o: usize| u64::from_ne_bytes(bytes[o..o + 8].try_into().unwrap());
    if n < 232 {
        // Processes of other users refuse task info; their bare existence is still worth reporting.
        return if unsafe { sys_kill(pid as c_int, 0) } == 0 || std::io::Error::last_os_error().raw_os_error() == Some(1)
        {
            Some(ProcInfo::default())
        } else {
            None
        };
    }
    let cstr = |o: usize, len: usize| {
        let s = &bytes[o..o + len];
        let end = s.iter().position(|b| *b == 0).unwrap_or(len);
        OsString::from_vec(s[..end].to_vec())
    };
    let ppid = u32_at(16);
    let name = {
        let long = cstr(64, 32);
        if long.is_empty() { cstr(48, 16) } else { long }
    };
    let status = match u32_at(4) {
        1 => ProcessStatus::Idle,
        2 => ProcessStatus::Run,
        3 => ProcessStatus::Sleep,
        4 => ProcessStatus::Stop,
        5 => ProcessStatus::Zombie,
        n => ProcessStatus::Unknown(n),
    };
    let (numer, denom) = timebase();
    let cpu_abs = u64_at(136 + 16) + u64_at(136 + 24);
    let mut info = ProcInfo {
        parent: if ppid == 0 { None } else { Some(ppid) },
        name,
        start_time: u64_at(120),
        virtual_memory: u64_at(136),
        memory: u64_at(136 + 8),
        cpu_ms: cpu_abs * numer / denom / 1_000_000,
        status,
        ..ProcInfo::default()
    };
    if want.exe {
        let mut path = vec![0u8; 4096];
        let len = unsafe { proc_pidpath(pid as c_int, path.as_mut_ptr().cast(), path.len() as u32) };
        if len > 0 {
            path.truncate(len as usize);
            info.exe = Some(PathBuf::from(OsString::from_vec(path)));
        }
    }
    // Current limit: cmd and cwd are not read (they need KERN_PROCARGS2 and PROC_PIDVNODEPATHINFO); add them when used.
    let _ = (want.cmd, want.cwd);
    Some(info)
}

pub(crate) fn kill(pid: u32) -> bool {
    unsafe { sys_kill(pid as c_int, 9) == 0 }
}

/// struct statfs with 64-bit inodes.
#[repr(C)]
struct StatFs {
    bsize: u32,
    iosize: i32,
    blocks: u64,
    bfree: u64,
    bavail: u64,
    files: u64,
    ffree: u64,
    fsid: [i32; 2],
    owner: u32,
    fs_type: u32,
    flags: u32,
    fssubtype: u32,
    fstypename: [c_char; 16],
    mntonname: [c_char; 1024],
    mntfromname: [c_char; 1024],
    flags_ext: u32,
    reserved: [u32; 7],
}

const MNT_RDONLY: u32 = 0x1;
const MNT_LOCAL: u32 = 0x1000;
const MNT_DONTBROWSE: u32 = 0x0010_0000;

pub(crate) fn disks() -> Vec<Disk> {
    let n = unsafe { getfsstat(std::ptr::null_mut(), 0, 2) };
    if n <= 0 {
        return Vec::new();
    }
    let mut list: Vec<StatFs> = (0..n as usize + 4).map(|_| unsafe { std::mem::zeroed() }).collect();
    let got = unsafe { getfsstat(list.as_mut_ptr(), (list.len() * std::mem::size_of::<StatFs>()) as c_int, 2) };
    list.truncate(got.max(0) as usize);
    let text = |a: &[c_char]| unsafe { CStr::from_ptr(a.as_ptr()) }.to_string_lossy().into_owned();
    list.iter()
        .filter(|s| s.flags & MNT_LOCAL != 0 && s.flags & MNT_DONTBROWSE == 0 && s.blocks > 0)
        .map(|s| Disk {
            name: text(&s.mntfromname).into(),
            file_system: text(&s.fstypename).into(),
            mount_point: PathBuf::from(text(&s.mntonname)),
            total_space: s.blocks * s.bsize as u64,
            available_space: s.bavail * s.bsize as u64,
            removable: false,
            read_only: s.flags & MNT_RDONLY != 0,
            // Current limit: every Mac sold since 2020 boots from SSD; ask IOKit when HDDs matter.
            kind: DiskKind::SSD,
        })
        .collect()
}

pub(crate) fn networks() -> HashMap<String, NetworkData> {
    // Current limit: traffic counters (if_data on AF_LINK entries) are not read; interfaces and addresses are.
    crate::ifaddrs::interfaces()
}
