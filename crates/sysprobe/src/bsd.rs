//! FreeBSD, NetBSD, OpenBSD and DragonFly: everything through sysctl(3) with numeric or named MIBs. Struct layouts (kinfo_proc,
//! kinfo_proc2, statfs, uvmexp) are read at byte offsets taken from each system's headers, every read is bounds-checked
//! and a short or odd reply gives "no data" instead of garbage. Mounts come from getfsstat on FreeBSD and from `df`
//! and `mount` elsewhere; interface addresses and traffic counters come from getifaddrs like on macOS.
//!
//! let total = mib_u64(&[CTL_HW, 19]).unwrap_or(0); // HW_PHYSMEM64:
//! struct uvmexp: ints; free is word 4, inactive 6, swpages 26, swpginuse 27.

use crate::{Disk, DiskKind, Mem, NetworkData, ProcInfo, ProcessStatus, Ticks};
use std::collections::HashMap;
#[cfg(target_os = "freebsd")]
use std::ffi::CStr;
#[cfg(not(target_os = "openbsd"))]
use std::ffi::CString;
use std::ffi::OsString;
#[cfg(not(target_os = "openbsd"))]
use std::os::raw::c_char;
use std::os::raw::{c_int, c_uint, c_void};
use std::os::unix::ffi::OsStringExt;
use std::path::PathBuf;

#[cfg(target_os = "freebsd")]
pub(crate) const NAME: &str = "FreeBSD";
#[cfg(target_os = "dragonfly")]
pub(crate) const NAME: &str = "DragonFly";
#[cfg(target_os = "netbsd")]
pub(crate) const NAME: &str = "NetBSD";
#[cfg(target_os = "openbsd")]
pub(crate) const NAME: &str = "OpenBSD";

unsafe extern "C" {
    fn sysctl(
        name: *const c_int,
        namelen: c_uint,
        old: *mut c_void,
        oldlen: *mut usize,
        new: *const c_void,
        newlen: usize,
    ) -> c_int;
    #[cfg(not(target_os = "openbsd"))]
    fn sysctlbyname(
        name: *const c_char,
        old: *mut c_void,
        oldlen: *mut usize,
        new: *const c_void,
        newlen: usize,
    ) -> c_int;
    #[cfg(target_os = "freebsd")]
    fn sysctlnametomib(name: *const c_char, mib: *mut c_int, len: *mut usize) -> c_int;
    #[link_name = "kill"]
    fn sys_kill(pid: c_int, sig: c_int) -> c_int;
    #[cfg(target_os = "freebsd")]
    fn getfsstat(buf: *mut StatFs, size: c_long, flags: c_int) -> c_int;
}

#[cfg(target_os = "freebsd")]
use std::os::raw::c_long;

pub(crate) struct Want {
    pub exe: bool,
    pub cmd: bool,
    pub cwd: bool,
}

const CTL_KERN: c_int = 1;
#[cfg(target_os = "openbsd")]
const CTL_VM: c_int = 2;
const CTL_HW: c_int = 6;
const KERN_OSTYPE: c_int = 1;
const KERN_OSRELEASE: c_int = 2;
const KERN_VERSION: c_int = 4;
const KERN_HOSTNAME: c_int = 10;
const HW_MODEL: c_int = 2;
const HW_NCPU: c_int = 3;
const HW_PAGESIZE: c_int = 7;
#[cfg(target_os = "openbsd")]
const HW_CPUSPEED: c_int = 12;
const KERN_PROC_ALL: c_int = 0;
const KERN_PROC_PID: c_int = 1;

#[cfg(any(target_os = "freebsd", target_os = "dragonfly"))]
const KERN_BOOTTIME: c_int = 21;
#[cfg(target_os = "openbsd")]
const KERN_BOOTTIME: c_int = 21;
#[cfg(target_os = "netbsd")]
const KERN_BOOTTIME: c_int = 83;

/// Runs sysctl with a MIB and returns the reply bytes.
fn mib_bytes(mib: &[c_int], cap: usize) -> Option<Vec<u8>> {
    let mut len = cap;
    let mut buf = vec![0u8; cap];
    let r =
        unsafe { sysctl(mib.as_ptr(), mib.len() as c_uint, buf.as_mut_ptr().cast(), &mut len, std::ptr::null(), 0) };
    if r != 0 {
        return None;
    }
    buf.truncate(len);
    Some(buf)
}

/// A reply whose size is not known up front: ask for the size, then read with some slack for growth.
#[cfg(any(target_os = "freebsd", target_os = "dragonfly"))]
fn mib_grow(mib: &[c_int]) -> Option<Vec<u8>> {
    let mut len = 0usize;
    if unsafe { sysctl(mib.as_ptr(), mib.len() as c_uint, std::ptr::null_mut(), &mut len, std::ptr::null(), 0) } != 0 {
        return None;
    }
    mib_bytes(mib, len + len / 8 + 4096)
}

fn mib_u64(mib: &[c_int]) -> Option<u64> {
    let b = mib_bytes(mib, 8)?;
    match b.len() {
        4 => Some(u32::from_ne_bytes(b[..4].try_into().ok()?) as u64),
        8 => Some(u64::from_ne_bytes(b[..8].try_into().ok()?)),
        _ => None,
    }
}

fn text(mut b: Vec<u8>) -> String {
    while b.last() == Some(&0) {
        b.pop();
    }
    String::from_utf8_lossy(&b).into_owned()
}

#[cfg(not(target_os = "openbsd"))]
fn named_bytes(name: &str, cap: usize) -> Option<Vec<u8>> {
    let c = CString::new(name).ok()?;
    let mut len = cap;
    let mut buf = vec![0u8; cap];
    if unsafe { sysctlbyname(c.as_ptr(), buf.as_mut_ptr().cast(), &mut len, std::ptr::null(), 0) } != 0 {
        return None;
    }
    buf.truncate(len);
    Some(buf)
}

#[cfg(not(target_os = "openbsd"))]
fn named_u64(name: &str) -> Option<u64> {
    let b = named_bytes(name, 8)?;
    match b.len() {
        4 => Some(u32::from_ne_bytes(b[..4].try_into().ok()?) as u64),
        8 => Some(u64::from_ne_bytes(b[..8].try_into().ok()?)),
        _ => None,
    }
}

fn u32_at(b: &[u8], off: usize) -> Option<u32> {
    Some(u32::from_ne_bytes(b.get(off..off + 4)?.try_into().ok()?))
}

fn i32_at(b: &[u8], off: usize) -> Option<i32> {
    u32_at(b, off).map(|v| v as i32)
}

fn u64_at(b: &[u8], off: usize) -> Option<u64> {
    Some(u64::from_ne_bytes(b.get(off..off + 8)?.try_into().ok()?))
}

fn cstr_at(b: &[u8], off: usize, max: usize) -> String {
    let s = b.get(off..(off + max).min(b.len())).unwrap_or(&[]);
    let end = s.iter().position(|&c| c == 0).unwrap_or(s.len());
    String::from_utf8_lossy(&s[..end]).into_owned()
}

fn page_size() -> u64 {
    mib_u64(&[CTL_HW, HW_PAGESIZE]).filter(|&p| p > 0).unwrap_or(4096)
}

fn ncpu() -> usize {
    mib_u64(&[CTL_HW, HW_NCPU]).map_or(1, |n| n.max(1) as usize)
}

pub(crate) fn memory() -> Mem {
    let page = page_size();
    #[cfg(target_os = "freebsd")]
    {
        // Same vm.stats names as FreeBSD; swap is vm.swap_size and the two use counters, all in pages.
        let total = named_u64("hw.physmem").unwrap_or(0);
        let pages = |n: &str| named_u64(n).unwrap_or(0) * page;
        let free = pages("vm.stats.vm.v_free_count");
        let available = free + pages("vm.stats.vm.v_inactive_count") + pages("vm.stats.vm.v_cache_count");
        let (swap_total, swap_used) = freebsd_swap(page);
        return Mem {
            total,
            available: available.min(total),
            free,
            swap_total,
            swap_free: swap_total.saturating_sub(swap_used),
        };
    }
    #[cfg(target_os = "dragonfly")]
    {
        let total = named_u64("hw.physmem").unwrap_or(0);
        let pages = |n: &str| named_u64(n).unwrap_or(0) * page;
        let free = pages("vm.stats.vm.v_free_count");
        let available = free + pages("vm.stats.vm.v_inactive_count") + pages("vm.stats.vm.v_cache_count");
        let swap_total = pages("vm.swap_size");
        let swap_used = pages("vm.swap_anon_use") + pages("vm.swap_cache_use");
        return Mem {
            total,
            available: available.min(total),
            free,
            swap_total,
            swap_free: swap_total.saturating_sub(swap_used),
        };
    }
    #[cfg(target_os = "netbsd")]
    {
        // struct uvmexp_sysctl: all int64; free is word 4, inactive 6, swpages 17, swpginuse 18.
        let total = named_u64("hw.physmem64").unwrap_or(0);
        let Some(b) = named_bytes("vm.uvmexp2", 1024) else { return Mem { total, ..Mem::default() } };
        let w = |i: usize| u64_at(&b, i * 8).unwrap_or(0);
        let free = w(4) * page;
        let available = (w(4) + w(6)) * page;
        return Mem {
            total,
            available: available.min(total),
            free,
            swap_total: w(17) * page,
            swap_free: w(17).saturating_sub(w(18)) * page,
        };
    }
    #[cfg(target_os = "openbsd")]
    {
        // HW_PHYSMEM64
        let total = mib_u64(&[CTL_HW, 19]).unwrap_or(0);
        let Some(b) = mib_bytes(&[CTL_VM, 4], 1024) else { return Mem { total, ..Mem::default() } };
        let w = |i: usize| u32_at(&b, i * 4).unwrap_or(0) as u64;
        let free = w(4) * page;
        let available = (w(4) + w(6)) * page;
        return Mem {
            total,
            available: available.min(total),
            free,
            swap_total: w(26) * page,
            swap_free: w(26).saturating_sub(w(27)) * page,
        };
    }
}

/// Swap devices through vm.swap_info: struct xswdev is { u32 version; u64 dev; i32 flags; i32 nblks; i32 used; }, sizes in pages.
#[cfg(target_os = "freebsd")]
fn freebsd_swap(page: u64) -> (u64, u64) {
    let mut mib = [0 as c_int; 8];
    let mut n = mib.len();
    let name = CString::new("vm.swap_info").unwrap();
    if unsafe { sysctlnametomib(name.as_ptr(), mib.as_mut_ptr(), &mut n) } != 0 || n + 1 > mib.len() {
        return (0, 0);
    }
    let (mut total, mut used) = (0u64, 0u64);
    for i in 0..64 {
        mib[n] = i;
        let Some(b) = mib_bytes(&mib[..n + 1], 64) else { break };
        let (Some(nblks), Some(u)) = (i32_at(&b, 20), i32_at(&b, 24)) else { break };
        total += nblks.max(0) as u64 * page;
        used += u.max(0) as u64 * page;
    }
    (total, used)
}

/// Busy and total of a [user, nice, system, (spin,) interrupt, idle] counter list; `idle` is the last entry.
fn ticks_of(c: &[u64]) -> Ticks {
    let total: u64 = c.iter().sum();
    Ticks { busy: total.saturating_sub(c.last().copied().unwrap_or(0)), total }
}

pub(crate) fn cpu_ticks() -> (Ticks, Vec<Ticks>) {
    let n = ncpu();
    #[cfg(any(target_os = "freebsd", target_os = "dragonfly"))]
    {
        // kern.cp_time is five longs (user nice system interrupt idle); kern.cp_times has them for every processor.
        let long = std::mem::size_of::<std::os::raw::c_long>();
        let parse = |b: &[u8]| -> Vec<u64> {
            b.chunks_exact(long)
                .map(|c| {
                    if long == 8 {
                        u64::from_ne_bytes(c.try_into().unwrap())
                    } else {
                        u32::from_ne_bytes(c.try_into().unwrap()) as u64
                    }
                })
                .collect()
        };
        let all = named_bytes("kern.cp_time", 5 * long).map(|b| ticks_of(&parse(&b))).unwrap_or_default();
        let each = named_bytes("kern.cp_times", n * 5 * long)
            .map(|b| parse(&b).chunks(5).map(ticks_of).collect())
            .unwrap_or_default();
        return (all, each);
    }
    #[cfg(target_os = "netbsd")]
    {
        // kern.cp_time without an index sums the processors; with the processor number it is that processor's five uint64.
        let one = |mib: &[c_int]| {
            mib_bytes(mib, 40).map(|b| ticks_of(&(0..5).filter_map(|i| u64_at(&b, i * 8)).collect::<Vec<_>>()))
        };
        let all = one(&[CTL_KERN, 51]).unwrap_or_default();
        let each = (0..n as c_int).map(|i| one(&[CTL_KERN, 51, i]).unwrap_or_default()).collect();
        return (all, each);
    }
    #[cfg(target_os = "openbsd")]
    {
        // KERN_CPTIME is five longs; KERN_CPTIME2 with a processor number is six uint64 (user nice sys spin intr idle).
        let all = mib_bytes(&[CTL_KERN, 40], 40)
            .map(|b| ticks_of(&(0..5).filter_map(|i| u64_at(&b, i * 8)).collect::<Vec<_>>()))
            .unwrap_or_default();
        let each = (0..n as c_int)
            .map(|i| {
                mib_bytes(&[CTL_KERN, 71, i], 48)
                    .map(|b| ticks_of(&(0..6).filter_map(|k| u64_at(&b, k * 8)).collect::<Vec<_>>()))
                    .unwrap_or_default()
            })
            .collect();
        return (all, each);
    }
}

pub(crate) fn cpu_info() -> Vec<(String, String, String, u64)> {
    let model = mib_bytes(&[CTL_HW, HW_MODEL], 256).map(text).unwrap_or_default();
    #[cfg(target_os = "freebsd")]
    let mhz = named_u64("dev.cpu.0.freq").or_else(|| named_u64("hw.clockrate")).unwrap_or(0);
    #[cfg(target_os = "dragonfly")]
    let mhz = named_u64("hw.tsc_frequency").map_or(0, |hz| hz / 1_000_000);
    #[cfg(target_os = "openbsd")]
    let mhz = mib_u64(&[CTL_HW, HW_CPUSPEED]).unwrap_or(0);
    // NetBSD: the x86 TSC frequency in Hz (machdep.tsc.frequency); other architectures report 0.
    #[cfg(target_os = "netbsd")]
    let mhz = named_u64("machdep.tsc.frequency").map_or(0, |hz| hz / 1_000_000);
    (0..ncpu()).map(|i| (format!("cpu{i}"), model.clone(), String::new(), mhz)).collect()
}

pub(crate) fn physical_core_count() -> Option<usize> {
    #[cfg(target_os = "freebsd")]
    if let Some(c) = named_u64("kern.smp.cores").filter(|&c| c > 0) {
        return Some(c as usize);
    }
    Some(ncpu())
}

pub(crate) fn boot_time() -> u64 {
    // struct timeval; tv_sec is the first word (8 bytes on 64-bit, 4 on 32-bit systems whose time_t is 32 bits).
    mib_bytes(&[CTL_KERN, KERN_BOOTTIME], 16).and_then(|b| u64_at(&b, 0)).unwrap_or(0)
}

pub(crate) fn host_name() -> Option<String> {
    mib_bytes(&[CTL_KERN, KERN_HOSTNAME], 256).map(text).filter(|s| !s.is_empty())
}

pub(crate) fn os_version() -> Option<String> {
    mib_bytes(&[CTL_KERN, KERN_OSRELEASE], 128).map(text).filter(|s| !s.is_empty())
}

pub(crate) fn kernel_version() -> Option<String> {
    // The kernel version is a banner of several lines; the first line is the useful one.
    mib_bytes(&[CTL_KERN, KERN_VERSION], 512)
        .map(text)
        .and_then(|s| s.lines().next().map(str::to_string))
        .filter(|s| !s.is_empty())
}

#[allow(dead_code)]
fn os_type() -> Option<String> {
    mib_bytes(&[CTL_KERN, KERN_OSTYPE], 64).map(text)
}

/// Where the process table lives and how its entries are laid out.
#[cfg(any(target_os = "freebsd", target_os = "dragonfly"))]
const KERN_PROC: c_int = 14;
/// KERN_PROC2
#[cfg(target_os = "netbsd")]
const KERN_PROC: c_int = 47;
#[cfg(target_os = "openbsd")]
const KERN_PROC: c_int = 66;

/// Bytes read from each process entry; the kernel copies no more than its own struct and strides by this size.
/// sizeof(struct kinfo_proc) on DragonFly x86_64: 1048 (the entries carry no size field, so the stride is fixed).
#[cfg(target_os = "dragonfly")]
const DF_ENTRY: usize = 1048;

#[cfg(not(any(target_os = "freebsd", target_os = "dragonfly")))]
const ENTRY: usize = 640;

/// The fields used from one process entry.
struct Entry {
    pid: u32,
    ppid: u32,
    comm: String,
    rss_pages: u64,
    vsize: u64,
    cpu_ms: u64,
    start: u64,
    stat: i32,
}

#[allow(unused_variables)]
fn parse_entry(e: &[u8], page: u64) -> Option<Entry> {
    #[cfg(target_os = "freebsd")]
    {
        // struct kinfo_proc, LP64 (offsets from sys/user.h): ki_pid 72, ki_ppid 76, ki_size 256, ki_rssize 264,
        // ki_runtime (microseconds) 328, ki_start 336, ki_stat 388, ki_comm 447.
        if cfg!(not(target_pointer_width = "64")) {
            return None;
        }
        let pid = i32_at(e, 72)?;
        if pid < 0 || i32_at(e, 0)? as usize != e.len() {
            return None;
        }
        return Some(Entry {
            pid: pid as u32,
            ppid: i32_at(e, 76)?.max(0) as u32,
            comm: cstr_at(e, 447, 20),
            rss_pages: u64_at(e, 264)?,
            vsize: u64_at(e, 256)?,
            cpu_ms: u64_at(e, 328)? / 1000,
            start: u64_at(e, 336)?,
            stat: *e.get(388)? as i32,
        });
    }
    #[cfg(target_os = "dragonfly")]
    {
        // struct kinfo_proc, LP64 (sys/kinfo.h): kp_stat 12, kp_start (timeval) 96, kp_comm 112 (17), kp_pid 220,
        // kp_ppid 224, kp_vm_map_size 312, kp_vm_rssize 320, kp_ru ru_utime 368 and ru_stime 384 (timevals).
        if cfg!(not(target_pointer_width = "64")) || e.len() != DF_ENTRY {
            return None;
        }
        let pid = i32_at(e, 220)?;
        if pid < 0 {
            return None;
        }
        let micros = |at: usize| Some(u64_at(e, at)?.saturating_mul(1_000_000).saturating_add(u64_at(e, at + 8)?));
        return Some(Entry {
            pid: pid as u32,
            ppid: i32_at(e, 224)?.max(0) as u32,
            comm: cstr_at(e, 112, 17),
            rss_pages: u64_at(e, 320)?,
            vsize: u64_at(e, 312)?,
            cpu_ms: (micros(368)? + micros(384)?) / 1000,
            start: u64_at(e, 96)?,
            stat: i32_at(e, 12)?,
        });
    }
    #[cfg(target_os = "netbsd")]
    {
        // struct kinfo_proc2 (fixed-width fields, sys/sysctl.h): p_pid 116, p_ppid 120, p_stat 360, p_comm 368 (24),
        // p_vm_rssize 432, p_vm_tsize 436, p_vm_dsize 440, p_vm_ssize 444, p_uvalid 448, p_ustart_sec 456, p_rtime 228/232.
        let pid = i32_at(e, 116)?;
        if pid <= 0 {
            return None;
        }
        let valid = u64_at(e, 448)? != 0;
        let vsize =
            (i32_at(e, 436)?.max(0) as u64 + i32_at(e, 440)?.max(0) as u64 + i32_at(e, 444)?.max(0) as u64) * page;
        return Some(Entry {
            pid: pid as u32,
            ppid: i32_at(e, 120)?.max(0) as u32,
            comm: cstr_at(e, 368, 24),
            rss_pages: i32_at(e, 432)?.max(0) as u64,
            vsize,
            cpu_ms: u32_at(e, 228)? as u64 * 1000 + u32_at(e, 232)? as u64 / 1000,
            start: if valid { u32_at(e, 456)? as u64 } else { 0 },
            stat: *e.get(360)? as i32,
        });
    }
    #[cfg(target_os = "openbsd")]
    {
        // struct kinfo_proc (sys/sysctl.h): p_pid 108, p_ppid 112, p_rtime_sec 220, p_rtime_usec 224, p_stat 304,
        // p_comm 312 (24), p_vm_rssize 384, p_vm_tsize 388, p_vm_dsize 392, p_vm_ssize 396, p_uvalid 400, p_ustart_sec 408.
        let pid = i32_at(e, 108)?;
        if pid <= 0 {
            return None;
        }
        let valid = u64_at(e, 400)? != 0;
        let vsize =
            (i32_at(e, 388)?.max(0) as u64 + i32_at(e, 392)?.max(0) as u64 + i32_at(e, 396)?.max(0) as u64) * page;
        return Some(Entry {
            pid: pid as u32,
            ppid: i32_at(e, 112)?.max(0) as u32,
            comm: cstr_at(e, 312, 24),
            rss_pages: i32_at(e, 384)?.max(0) as u64,
            vsize,
            cpu_ms: u32_at(e, 220)? as u64 * 1000 + u32_at(e, 224)? as u64 / 1000,
            start: if valid { u64_at(e, 408)? } else { 0 },
            stat: *e.get(304)? as i32,
        });
    }
}

fn status_of(stat: i32) -> ProcessStatus {
    // SIDL 1, SRUN 2, SSLEEP 3, SSTOP 4, SZOMB 5, SWAIT 6, SLOCK 7.
    #[cfg(target_os = "freebsd")]
    return match stat {
        1 => ProcessStatus::Idle,
        2 => ProcessStatus::Run,
        3 | 6 => ProcessStatus::Sleep,
        4 => ProcessStatus::Stop,
        5 => ProcessStatus::Zombie,
        7 => ProcessStatus::LockBlocked,
        n => ProcessStatus::Unknown(n as u32),
    };
    // enum procstat: SIDL 1, SACTIVE 2, SSTOP 3, SZOMB 4, SCORE 5 (dumping core).
    #[cfg(target_os = "dragonfly")]
    return match stat {
        1 => ProcessStatus::Idle,
        2 => ProcessStatus::Run,
        3 => ProcessStatus::Stop,
        4 => ProcessStatus::Zombie,
        5 => ProcessStatus::Dead,
        n => ProcessStatus::Unknown(n as u32),
    };
    // SIDL 1, SACTIVE 2, SDYING 3, SSTOP 4, SZOMB 5, SDEAD 6.
    #[cfg(target_os = "netbsd")]
    return match stat {
        1 => ProcessStatus::Idle,
        2 => ProcessStatus::Run,
        3 | 6 => ProcessStatus::Dead,
        4 => ProcessStatus::Stop,
        5 => ProcessStatus::Zombie,
        n => ProcessStatus::Unknown(n as u32),
    };
    // SIDL 1, SRUN 2, SSLEEP 3, SSTOP 4, SZOMB 5, SDEAD 6, SONPROC 7.
    #[cfg(target_os = "openbsd")]
    return match stat {
        1 => ProcessStatus::Idle,
        2 | 7 => ProcessStatus::Run,
        3 => ProcessStatus::Sleep,
        4 => ProcessStatus::Stop,
        5 => ProcessStatus::Zombie,
        6 => ProcessStatus::Dead,
        n => ProcessStatus::Unknown(n as u32),
    };
}

/// The process entries a MIB tail selects ([] for all, [KERN_PROC_PID, pid] for one).
fn entries(selector: &[c_int]) -> Vec<Entry> {
    let page = page_size();
    let mut mib = vec![CTL_KERN, KERN_PROC];
    mib.extend_from_slice(selector);
    #[cfg(any(target_os = "freebsd", target_os = "dragonfly"))]
    let data = {
        if selector.is_empty() {
            mib.push(KERN_PROC_ALL);
        }
        mib_grow(&mib)
    };
    #[cfg(not(any(target_os = "freebsd", target_os = "dragonfly")))]
    let data = {
        if selector.is_empty() {
            mib.extend_from_slice(&[KERN_PROC_ALL, 0]);
        }
        // NetBSD and OpenBSD: [.., elem_size, elem_count]; ask for the count first, then read that many.
        mib.push(ENTRY as c_int);
        mib.push(0);
        let count_at = mib.len() - 1;
        let mut len = 0usize;
        if unsafe { sysctl(mib.as_ptr(), mib.len() as c_uint, std::ptr::null_mut(), &mut len, std::ptr::null(), 0) }
            != 0
        {
            None
        } else {
            mib[count_at] = (len / ENTRY + 16) as c_int;
            mib_bytes(&mib, (len / ENTRY + 16) * ENTRY)
        }
    };
    let Some(data) = data else { return Vec::new() };
    #[cfg(target_os = "freebsd")]
    {
        let mut out = Vec::new();
        let mut at = 0;
        while at + 4 <= data.len() {
            let size = i32_at(&data, at).unwrap_or(0) as usize;
            if size < 8 || at + size > data.len() {
                break;
            }
            out.extend(parse_entry(&data[at..at + size], page));
            at += size;
        }
        out
    }
    #[cfg(target_os = "dragonfly")]
    {
        data.chunks_exact(DF_ENTRY).filter_map(|e| parse_entry(e, page)).collect()
    }
    #[cfg(not(any(target_os = "freebsd", target_os = "dragonfly")))]
    {
        data.chunks_exact(ENTRY).filter_map(|e| parse_entry(e, page)).collect()
    }
}

pub(crate) fn pids() -> Vec<u32> {
    entries(&[]).into_iter().map(|e| e.pid).collect()
}

/// NUL-separated strings from a sysctl reply, as separate values.
fn split_nul(b: Vec<u8>) -> Vec<OsString> {
    let mut parts: Vec<&[u8]> = b.split(|&c| c == 0).collect();
    while parts.last().is_some_and(|p| p.is_empty()) {
        parts.pop();
    }
    parts.into_iter().map(|p| OsString::from_vec(p.to_vec())).collect()
}

pub(crate) type Table = ();

pub(crate) fn table() -> Table {}

pub(crate) fn process(pid: u32, want: Want, _: &Table) -> Option<ProcInfo> {
    let e = entries(&[KERN_PROC_PID, pid as c_int]).into_iter().find(|e| e.pid == pid)?;
    let page = page_size();
    #[allow(unused_mut)]
    let (mut exe, mut cmd, mut cwd) = (None, Vec::new(), None);
    #[cfg(target_os = "freebsd")]
    {
        // kern.proc.pathname (12) and kern.proc.args (7) take the pid as the last MIB entry.
        if want.exe {
            exe = mib_bytes(&[CTL_KERN, KERN_PROC, 12, pid as c_int], 4096)
                .map(text)
                .filter(|s| !s.is_empty())
                .map(PathBuf::from);
        }
        if want.cmd {
            cmd = mib_bytes(&[CTL_KERN, KERN_PROC, 7, pid as c_int], 262_144).map(split_nul).unwrap_or_default();
        }
        if want.cwd {
            // KERN_PROC_CWD (42) answers with one struct kinfo_file: kf_structsize first, the path array (PATH_MAX)
            // is its last member, so the path starts 1024 bytes before the end of the record.
            cwd = mib_bytes(&[CTL_KERN, KERN_PROC, 42, pid as c_int], 4096).and_then(|b| {
                let size = (i32_at(&b, 0)? as usize).min(b.len());
                let p = cstr_at(&b, size.checked_sub(1024)?, 1024);
                (!p.is_empty()).then(|| PathBuf::from(p))
            });
        }
    }
    #[cfg(target_os = "dragonfly")]
    {
        // kern.proc.args (7), kern.proc.cwd (8) and kern.proc.pathname (9) take the pid as the last MIB entry.
        let path = |what: c_int| {
            mib_bytes(&[CTL_KERN, KERN_PROC, what, pid as c_int], 4096)
                .map(text)
                .filter(|s| !s.is_empty())
                .map(PathBuf::from)
        };
        if want.exe {
            exe = path(9);
        }
        if want.cmd {
            cmd = mib_bytes(&[CTL_KERN, KERN_PROC, 7, pid as c_int], 262_144).map(split_nul).unwrap_or_default();
        }
        if want.cwd {
            cwd = path(8);
        }
    }
    #[cfg(target_os = "netbsd")]
    {
        // {KERN, KERN_PROC_ARGS 48, pid, what}: KERN_PROC_ARGV 1, KERN_PROC_PATHNAME 5, KERN_PROC_CWD 6.
        let by = |what: c_int| mib_bytes(&[CTL_KERN, 48, pid as c_int, what], 262_144);
        if want.exe {
            exe = by(5).map(text).filter(|s| !s.is_empty()).map(PathBuf::from);
        }
        if want.cmd {
            cmd = by(1).map(split_nul).unwrap_or_default();
        }
        // KERN_PROC_CWD (78) answers with the path. KERN_PROC_ARGS (55, pid, KERN_PROC_ARGV 1) answers with a pointer
        // array ended by NULL followed by the strings; the pointer values are not trusted, only the count
        // (KERN_PROC_NARGV 2) and the strings in order.
        if want.cwd {
            cwd = by(6).map(text).filter(|s| !s.is_empty()).map(PathBuf::from);
        }
    }
    #[cfg(target_os = "openbsd")]
    {
        if want.cwd {
            cwd = mib_bytes(&[CTL_KERN, 78, pid as c_int], 4096).map(text).filter(|s| !s.is_empty()).map(PathBuf::from);
        }
        if want.cmd || want.exe {
            let argc =
                mib_bytes(&[CTL_KERN, 55, pid as c_int, 2], 8).and_then(|b| i32_at(&b, 0)).unwrap_or(0).max(0) as usize;
            if let Some(b) = mib_bytes(&[CTL_KERN, 55, pid as c_int, 1], 262_144) {
                let skip = (argc + 1) * std::mem::size_of::<usize>();
                if argc > 0 && b.len() > skip {
                    cmd = split_nul(b[skip..].to_vec()).into_iter().take(argc).collect();
                }
            }
            // OpenBSD has no executable-path sysctl: argv[0] when it is a path, else a search of PATH.
            if want.exe {
                exe = cmd.first().and_then(|a| guess_exe(a, cwd.as_deref()));
            }
        }
    }
    Some(ProcInfo {
        parent: (e.ppid != 0 || pid == 1).then_some(e.ppid).filter(|&p| p != pid),
        name: OsString::from(e.comm),
        exe,
        cmd,
        cwd,
        memory: e.rss_pages * page,
        virtual_memory: e.vsize,
        cpu_ms: e.cpu_ms,
        start_time: e.start,
        status: status_of(e.stat),
    })
}

/// Finds the file argv[0] names: as given if it has a slash (relative to the process's directory), else the first
/// PATH entry holding it. A guess: the program may have changed its argv[0] or been replaced since it started.
#[cfg(target_os = "openbsd")]
fn guess_exe(arg0: &std::ffi::OsStr, cwd: Option<&std::path::Path>) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStrExt;
    let p = std::path::Path::new(arg0);
    if arg0.as_bytes().contains(&b'/') {
        let full = if p.is_absolute() { p.to_path_buf() } else { cwd?.join(p) };
        return full.is_file().then_some(full);
    }
    std::env::split_paths(&std::env::var_os("PATH")?).map(|d| d.join(p)).find(|f| f.is_file())
}

pub(crate) fn kill(pid: u32) -> bool {
    unsafe { sys_kill(pid as c_int, 9) == 0 }
}

/// struct statfs of FreeBSD 12 and later (f_version 0x20140518), from sys/mount.h.
#[cfg(target_os = "freebsd")]
#[repr(C)]
struct StatFs {
    version: u32,
    fs_type: u32,
    flags: u64,
    bsize: u64,
    iosize: u64,
    blocks: u64,
    bfree: u64,
    bavail: i64,
    files: u64,
    ffree: i64,
    syncwrites: u64,
    asyncwrites: u64,
    syncreads: u64,
    asyncreads: u64,
    nvnodelistsize: u32,
    spare0: u32,
    spare: [u64; 9],
    namemax: u32,
    owner: u32,
    fsid: [i32; 2],
    charspare: [c_char; 80],
    fstypename: [c_char; 16],
    mntfromname: [c_char; 1024],
    mntonname: [c_char; 1024],
}

pub(crate) fn disks() -> Vec<Disk> {
    #[cfg(target_os = "freebsd")]
    {
        const MNT_RDONLY: u64 = 1;
        const MNT_LOCAL: u64 = 0x1000;
        const MNT_NOWAIT: c_int = 2;
        let n = unsafe { getfsstat(std::ptr::null_mut(), 0, MNT_NOWAIT) };
        if n <= 0 {
            return Vec::new();
        }
        let mut list: Vec<StatFs> = (0..n as usize + 4).map(|_| unsafe { std::mem::zeroed() }).collect();
        let got =
            unsafe { getfsstat(list.as_mut_ptr(), (list.len() * std::mem::size_of::<StatFs>()) as c_long, MNT_NOWAIT) };
        list.truncate(got.max(0) as usize);
        let s = |a: &[c_char]| unsafe { CStr::from_ptr(a.as_ptr()) }.to_string_lossy().into_owned();
        return list
            .iter()
            .filter(|f| f.version == 0x2014_0518 && f.flags & MNT_LOCAL != 0 && f.blocks > 0)
            .map(|f| Disk {
                name: s(&f.mntfromname).into(),
                file_system: s(&f.fstypename).into(),
                mount_point: PathBuf::from(s(&f.mntonname)),
                total_space: f.blocks * f.bsize,
                available_space: f.bavail.max(0) as u64 * f.bsize,
                removable: false,
                read_only: f.flags & MNT_RDONLY != 0,
                kind: DiskKind::Unknown(-1),
            })
            .collect();
    }
    #[cfg(not(target_os = "freebsd"))]
    {
        df_mounts()
    }
}

/// Mounts from `df -kP` (sizes) joined with `mount` (file system type and read-only flag), for the systems whose statvfs
/// layout is not read here. Pseudo file systems have no device node and are left out.
#[cfg(not(target_os = "freebsd"))]
fn df_mounts() -> Vec<Disk> {
    let run = |cmd: &str, args: &[&str]| {
        std::process::Command::new(cmd)
            .args(args)
            .env("LC_ALL", "C")
            .output()
            .ok()
            .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
            .unwrap_or_default()
    };
    // NetBSD and OpenBSD: "/dev/wd0a on / type ffs (local, read-only)"; DragonFly: "ROOT on / (hammer2, local, read-only)".
    let mut kinds: HashMap<String, (String, bool)> = HashMap::new();
    for line in run("mount", &[]).lines() {
        let Some((dev, rest)) = line.split_once(" on ") else { continue };
        let (mount, info) = match rest.split_once(" type ") {
            Some((m, i)) => (m, i.replace(['(', ',', ')'], " ")),
            None => match rest.rsplit_once(" (") {
                Some((m, i)) => (m, i.replace([',', ')'], " ")),
                None => continue,
            },
        };
        let _ = dev;
        let fs = info.split_whitespace().next().unwrap_or("").to_string();
        kinds.insert(mount.trim().to_string(), (fs, info.split_whitespace().any(|w| w == "read-only")));
    }
    run("df", &["-kP"])
        .lines()
        .skip(1)
        .filter_map(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            // Filesystem 1024-blocks Used Available Capacity Mounted-on (the mount point may hold spaces)
            if f.len() < 6 {
                return None;
            }
            let mount = f[5..].join(" ");
            let (fs, ro) = kinds.get(&mount).cloned().unwrap_or_default();
            // Disks have a device node; HAMMER volumes (DragonFly) are named by label instead.
            if !f[0].starts_with("/dev/") && !fs.starts_with("hammer") {
                return None;
            }
            Some(Disk {
                name: f[0].into(),
                file_system: fs.into(),
                mount_point: PathBuf::from(mount),
                total_space: f[1].parse::<u64>().ok()? * 1024,
                available_space: f[3].parse::<u64>().ok()? * 1024,
                removable: false,
                read_only: ro,
                kind: DiskKind::Unknown(-1),
            })
        })
        .collect()
}

pub(crate) fn networks() -> HashMap<String, NetworkData> {
    crate::ifaddrs::interfaces()
}
