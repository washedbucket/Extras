//! Windows: GlobalMemoryStatusEx, NtQuerySystemInformation for per-processor times, the registry for the processor
//! name and clock, Toolhelp snapshots and process handles for processes, drive letters for disks and
//! GetAdaptersAddresses for interfaces.

use crate::{Disk, DiskKind, IpNetwork, MacAddr, Mem, NetworkData, ProcInfo, ProcessStatus, Ticks};
use std::collections::HashMap;
use std::ffi::{OsString, c_void};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::PathBuf;

pub(crate) const NAME: &str = "Windows";

type Handle = *mut c_void;

#[repr(C)]
struct MemoryStatusEx {
    length: u32,
    memory_load: u32,
    total_phys: u64,
    avail_phys: u64,
    total_page_file: u64,
    avail_page_file: u64,
    total_virtual: u64,
    avail_virtual: u64,
    avail_extended_virtual: u64,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct ProcessorTimes {
    idle: i64,
    kernel: i64,
    user: i64,
    dpc: i64,
    interrupt: i64,
    interrupt_count: u32,
}

#[repr(C)]
struct ProcessEntry {
    size: u32,
    usage: u32,
    pid: u32,
    heap_id: usize,
    module_id: u32,
    threads: u32,
    parent: u32,
    priority: i32,
    flags: u32,
    exe: [u16; 260],
}

#[repr(C)]
#[derive(Default)]
struct MemoryCounters {
    cb: u32,
    page_faults: u32,
    peak_working_set: usize,
    working_set: usize,
    quota_peak_paged: usize,
    quota_paged: usize,
    quota_peak_nonpaged: usize,
    quota_nonpaged: usize,
    pagefile: usize,
    peak_pagefile: usize,
}

#[repr(C)]
struct AdapterAddresses {
    length: u32,
    if_index: u32,
    next: *mut AdapterAddresses,
    adapter_name: *mut u8,
    first_unicast: *mut UnicastAddress,
    first_anycast: *mut c_void,
    first_multicast: *mut c_void,
    first_dns: *mut c_void,
    dns_suffix: *mut u16,
    description: *mut u16,
    friendly_name: *mut u16,
    physical_address: [u8; 8],
    physical_address_length: u32,
    _align: [u64; 0],
}

#[repr(C)]
struct UnicastAddress {
    length: u32,
    flags: u32,
    next: *mut UnicastAddress,
    sockaddr: *const u8,
    sockaddr_length: i32,
    prefix_origin: i32,
    suffix_origin: i32,
    dad_state: i32,
    valid_lifetime: u32,
    preferred_lifetime: u32,
    lease_lifetime: u32,
    prefix_length: u8,
    _align: [u64; 0],
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GlobalMemoryStatusEx(status: *mut MemoryStatusEx) -> i32;
    fn GetSystemTimes(idle: *mut u64, kernel: *mut u64, user: *mut u64) -> i32;
    fn GetLogicalProcessorInformationEx(relation: u32, buffer: *mut u8, length: *mut u32) -> i32;
    fn CreateToolhelp32Snapshot(flags: u32, pid: u32) -> Handle;
    fn Process32FirstW(snapshot: Handle, entry: *mut ProcessEntry) -> i32;
    fn Process32NextW(snapshot: Handle, entry: *mut ProcessEntry) -> i32;
    fn OpenProcess(access: u32, inherit: i32, pid: u32) -> Handle;
    fn CloseHandle(handle: Handle) -> i32;
    fn GetProcessTimes(process: Handle, creation: *mut u64, exit: *mut u64, kernel: *mut u64, user: *mut u64) -> i32;
    fn GetExitCodeProcess(process: Handle, code: *mut u32) -> i32;
    fn QueryFullProcessImageNameW(process: Handle, flags: u32, name: *mut u16, size: *mut u32) -> i32;
    fn K32GetProcessMemoryInfo(process: Handle, counters: *mut MemoryCounters, cb: u32) -> i32;
    fn TerminateProcess(process: Handle, code: u32) -> i32;
    fn GetTickCount64() -> u64;
    fn GetLogicalDriveStringsW(len: u32, buffer: *mut u16) -> u32;
    fn GetDiskFreeSpaceExW(root: *const u16, caller_free: *mut u64, total: *mut u64, free: *mut u64) -> i32;
    fn GetVolumeInformationW(
        root: *const u16,
        name: *mut u16,
        name_len: u32,
        serial: *mut u32,
        max_component: *mut u32,
        flags: *mut u32,
        fs_name: *mut u16,
        fs_len: u32,
    ) -> i32;
    fn GetDriveTypeW(root: *const u16) -> u32;
}

#[link(name = "ntdll")]
unsafe extern "system" {
    fn NtQuerySystemInformation(class: u32, info: *mut c_void, length: u32, returned: *mut u32) -> i32;
}

#[link(name = "advapi32")]
unsafe extern "system" {
    fn RegGetValueW(
        key: isize,
        subkey: *const u16,
        value: *const u16,
        flags: u32,
        ty: *mut u32,
        data: *mut c_void,
        len: *mut u32,
    ) -> i32;
}

#[link(name = "iphlpapi")]
unsafe extern "system" {
    fn GetAdaptersAddresses(
        family: u32,
        flags: u32,
        reserved: *mut c_void,
        addresses: *mut AdapterAddresses,
        size: *mut u32,
    ) -> u32;
}

const INVALID_HANDLE: Handle = -1isize as Handle;
const HKEY_LOCAL_MACHINE: isize = 0x8000_0002u32 as i32 as isize;
const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
const STILL_ACTIVE: u32 = 259;

pub(crate) struct Want {
    pub exe: bool,
    pub cmd: bool,
    pub cwd: bool,
}

fn wide(s: &str) -> Vec<u16> {
    std::ffi::OsStr::new(s).encode_wide().chain(Some(0)).collect()
}

fn from_wide(w: &[u16]) -> String {
    let end = w.iter().position(|c| *c == 0).unwrap_or(w.len());
    String::from_utf16_lossy(&w[..end])
}

pub(crate) fn memory() -> Mem {
    let mut m: MemoryStatusEx = unsafe { std::mem::zeroed() };
    m.length = std::mem::size_of::<MemoryStatusEx>() as u32;
    if unsafe { GlobalMemoryStatusEx(&mut m) } == 0 {
        return Mem::default();
    }
    // The page file figures include physical memory; swap is what lies beyond it.
    let swap_total = m.total_page_file.saturating_sub(m.total_phys);
    let swap_free = m.avail_page_file.saturating_sub(m.avail_phys).min(swap_total);
    Mem { total: m.total_phys, available: m.avail_phys, free: m.avail_phys, swap_total, swap_free }
}

pub(crate) fn cpu_ticks() -> (Ticks, Vec<Ticks>) {
    let (mut idle, mut kernel, mut user) = (0u64, 0u64, 0u64);
    let global = if unsafe { GetSystemTimes(&mut idle, &mut kernel, &mut user) } != 0 {
        // Kernel time includes idle time.
        Ticks { busy: (kernel + user).saturating_sub(idle), total: kernel + user }
    } else {
        Ticks::default()
    };
    let count = std::thread::available_parallelism().map_or(1, |n| n.get()) * 2;
    let mut buf = vec![ProcessorTimes::default(); count];
    let mut returned = 0u32;
    let status = unsafe {
        NtQuerySystemInformation(
            8,
            buf.as_mut_ptr().cast(),
            (buf.len() * std::mem::size_of::<ProcessorTimes>()) as u32,
            &mut returned,
        )
    };
    if status < 0 {
        return (global, Vec::new());
    }
    buf.truncate(returned as usize / std::mem::size_of::<ProcessorTimes>());
    let each = buf.iter().map(|p| {
        let total = (p.kernel + p.user).max(0) as u64;
        Ticks { busy: total.saturating_sub(p.idle.max(0) as u64), total }
    });
    (global, each.collect())
}

fn registry(value: &str, out: &mut [u8]) -> Option<usize> {
    let key = wide(r"HARDWARE\DESCRIPTION\System\CentralProcessor\0");
    let name = wide(value);
    let mut len = out.len() as u32;
    // RRF_RT_ANY: take whatever type the value has.
    let r = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            key.as_ptr(),
            name.as_ptr(),
            0xffff,
            std::ptr::null_mut(),
            out.as_mut_ptr().cast(),
            &mut len,
        )
    };
    if r == 0 { Some(len as usize) } else { None }
}

pub(crate) fn cpu_info() -> Vec<(String, String, String, u64)> {
    let mut b = [0u8; 512];
    let brand = registry("ProcessorNameString", &mut b).map(|n| {
        let w: Vec<u16> = b[..n].as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        from_wide(&w).trim().to_string()
    });
    let mut v = [0u8; 256];
    let vendor = registry("VendorIdentifier", &mut v).map(|n| {
        let w: Vec<u16> = v[..n].as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        from_wide(&w).trim().to_string()
    });
    let (cpuid_brand, cpuid_vendor) = crate::cpuid_brand().unwrap_or_default();
    let brand = brand.filter(|b| !b.is_empty()).unwrap_or(cpuid_brand);
    let vendor = vendor.filter(|v| !v.is_empty()).unwrap_or(cpuid_vendor);
    let mut m = [0u8; 4];
    let mhz = registry("~MHz", &mut m).map_or(0, |_| u32::from_le_bytes(m) as u64);
    let count = std::thread::available_parallelism().map_or(1, |n| n.get());
    (0..count).map(|i| (format!("CPU {}", i + 1), brand.clone(), vendor.clone(), mhz)).collect()
}

pub(crate) fn physical_core_count() -> Option<usize> {
    let mut len = 0u32;
    unsafe { GetLogicalProcessorInformationEx(0, std::ptr::null_mut(), &mut len) };
    if len == 0 {
        return None;
    }
    let mut buf = vec![0u8; len as usize];
    if unsafe { GetLogicalProcessorInformationEx(0, buf.as_mut_ptr(), &mut len) } == 0 {
        return None;
    }
    // Each record starts with its relationship (u32) and size (u32).
    let (mut at, mut cores) = (0usize, 0usize);
    while at + 8 <= len as usize {
        let size = u32::from_le_bytes(buf[at + 4..at + 8].try_into().unwrap()) as usize;
        if size == 0 {
            break;
        }
        cores += 1;
        at += size;
    }
    Some(cores)
}

pub(crate) fn boot_time() -> u64 {
    crate::now_secs().saturating_sub(unsafe { GetTickCount64() } / 1000)
}

pub(crate) fn host_name() -> Option<String> {
    std::env::var("COMPUTERNAME").ok()
}

pub(crate) fn os_version() -> Option<String> {
    let key = wide(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion");
    let name = wide("DisplayVersion");
    let mut out = [0u16; 64];
    let mut len = (out.len() * 2) as u32;
    let r = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            key.as_ptr(),
            name.as_ptr(),
            0x2,
            std::ptr::null_mut(),
            out.as_mut_ptr().cast(),
            &mut len,
        )
    };
    if r == 0 { Some(from_wide(&out)) } else { None }
}

pub(crate) fn kernel_version() -> Option<String> {
    let key = wide(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion");
    let name = wide("CurrentBuildNumber");
    let mut out = [0u16; 64];
    let mut len = (out.len() * 2) as u32;
    let r = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            key.as_ptr(),
            name.as_ptr(),
            0x2,
            std::ptr::null_mut(),
            out.as_mut_ptr().cast(),
            &mut len,
        )
    };
    if r == 0 { Some(from_wide(&out)) } else { None }
}

/// Every process with its parent and executable name, from one Toolhelp snapshot.
fn snapshot() -> Vec<(u32, u32, String)> {
    let snap = unsafe { CreateToolhelp32Snapshot(0x2, 0) };
    if snap == INVALID_HANDLE {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut e: ProcessEntry = unsafe { std::mem::zeroed() };
    e.size = std::mem::size_of::<ProcessEntry>() as u32;
    let mut more = unsafe { Process32FirstW(snap, &mut e) } != 0;
    while more {
        out.push((e.pid, e.parent, from_wide(&e.exe)));
        more = unsafe { Process32NextW(snap, &mut e) } != 0;
    }
    unsafe { CloseHandle(snap) };
    out
}

pub(crate) fn pids() -> Vec<u32> {
    snapshot().into_iter().map(|(pid, _, _)| pid).collect()
}

fn filetime_secs(ft: u64) -> u64 {
    // FILETIME counts 100 ns steps from 1601; the Unix epoch is 11644473600 s later.
    (ft / 10_000_000).saturating_sub(11_644_473_600)
}

pub(crate) type Table = std::collections::HashMap<u32, (u32, String)>;

pub(crate) fn table() -> Table {
    snapshot().into_iter().map(|(pid, parent, name)| (pid, (parent, name))).collect()
}

pub(crate) fn process(pid: u32, want: Want, table: &Table) -> Option<ProcInfo> {
    let (parent, name) = table.get(&pid).cloned()?;
    let mut info = ProcInfo {
        parent: if parent == 0 { None } else { Some(parent) },
        name: OsString::from(name),
        ..ProcInfo::default()
    };
    let h = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if h.is_null() {
        return Some(info);
    }
    let mut code = 0u32;
    if unsafe { GetExitCodeProcess(h, &mut code) } != 0 && code != STILL_ACTIVE {
        info.status = ProcessStatus::Dead;
    }
    let (mut creation, mut exit, mut kernel, mut user) = (0u64, 0u64, 0u64, 0u64);
    if unsafe { GetProcessTimes(h, &mut creation, &mut exit, &mut kernel, &mut user) } != 0 {
        info.cpu_ms = (kernel + user) / 10_000;
        info.start_time = filetime_secs(creation);
    }
    let mut mc = MemoryCounters { cb: std::mem::size_of::<MemoryCounters>() as u32, ..MemoryCounters::default() };
    if unsafe { K32GetProcessMemoryInfo(h, &mut mc, mc.cb) } != 0 {
        info.memory = mc.working_set as u64;
        info.virtual_memory = mc.pagefile as u64;
    }
    if want.exe {
        let mut buf = [0u16; 32768];
        let mut size = buf.len() as u32;
        if unsafe { QueryFullProcessImageNameW(h, 0, buf.as_mut_ptr(), &mut size) } != 0 {
            info.exe = Some(PathBuf::from(OsString::from_wide(&buf[..size as usize])));
        }
    }
    // Current limit: cmd and cwd need the target's PEB through NtQueryInformationProcess; read them when a caller does.
    let _ = (want.cmd, want.cwd);
    unsafe { CloseHandle(h) };
    Some(info)
}

pub(crate) fn kill(pid: u32) -> bool {
    // PROCESS_TERMINATE
    let h = unsafe { OpenProcess(0x0001, 0, pid) };
    if h.is_null() {
        return false;
    }
    let ok = unsafe { TerminateProcess(h, 1) } != 0;
    unsafe { CloseHandle(h) };
    ok
}

pub(crate) fn disks() -> Vec<Disk> {
    let mut buf = [0u16; 512];
    let n = unsafe { GetLogicalDriveStringsW(buf.len() as u32, buf.as_mut_ptr()) } as usize;
    let mut out = Vec::new();
    for root in buf[..n.min(buf.len())].split(|c| *c == 0).filter(|r| !r.is_empty()) {
        let mut root_z = root.to_vec();
        root_z.push(0);
        let kind = unsafe { GetDriveTypeW(root_z.as_ptr()) };
        // 2 removable, 3 fixed, 4 network, 5 optical, 6 RAM disk.
        if kind == 5 {
            continue;
        }
        let (mut caller_free, mut total, mut free) = (0u64, 0u64, 0u64);
        if unsafe { GetDiskFreeSpaceExW(root_z.as_ptr(), &mut caller_free, &mut total, &mut free) } == 0 {
            continue;
        }
        let (mut name, mut fs) = ([0u16; 261], [0u16; 261]);
        let mut flags = 0u32;
        unsafe {
            GetVolumeInformationW(
                root_z.as_ptr(),
                name.as_mut_ptr(),
                261,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &mut flags,
                fs.as_mut_ptr(),
                261,
            )
        };
        out.push(Disk {
            name: from_wide(&name).into(),
            file_system: from_wide(&fs).into(),
            mount_point: PathBuf::from(String::from_utf16_lossy(root)),
            total_space: total,
            available_space: caller_free,
            removable: kind == 2,
            // FILE_READ_ONLY_VOLUME
            // Current limit: no seek-penalty query (IOCTL_STORAGE_QUERY_PROPERTY); add it when SSD vs HDD matters.
            read_only: flags & 0x0008_0000 != 0,
            kind: DiskKind::Unknown(-1),
        });
    }
    out
}

unsafe fn ip_of(sa: *const u8) -> Option<IpAddr> {
    unsafe {
        match u16::from_ne_bytes([*sa, *sa.add(1)]) {
            2 => {
                let b = std::slice::from_raw_parts(sa.add(4), 4);
                Some(IpAddr::V4(Ipv4Addr::new(b[0], b[1], b[2], b[3])))
            }
            23 => {
                let mut a = [0u8; 16];
                a.copy_from_slice(std::slice::from_raw_parts(sa.add(8), 16));
                Some(IpAddr::V6(Ipv6Addr::from(a)))
            }
            _ => None,
        }
    }
}

pub(crate) fn networks() -> HashMap<String, NetworkData> {
    let mut out = HashMap::new();
    let mut size = 16 * 1024u32;
    let mut buf: Vec<u64> = Vec::new();
    // GAA_FLAG_SKIP_ANYCAST | SKIP_MULTICAST | SKIP_DNS_SERVER; ERROR_BUFFER_OVERFLOW (111) asks for more room.
    for _ in 0..3 {
        buf = vec![0u64; size as usize / 8 + 1];
        match unsafe {
            GetAdaptersAddresses(0, 0x2 | 0x4 | 0x8, std::ptr::null_mut(), buf.as_mut_ptr().cast(), &mut size)
        } {
            0 => break,
            111 => continue,
            _ => return out,
        }
    }
    let mut cur = buf.as_ptr() as *const AdapterAddresses;
    while !cur.is_null() {
        let a = unsafe { &*cur };
        cur = a.next;
        let name = if a.friendly_name.is_null() {
            String::new()
        } else {
            let len = (0..).take_while(|&i| unsafe { *a.friendly_name.add(i) } != 0).count();
            String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(a.friendly_name, len) })
        };
        let mut data = NetworkData::default();
        if a.physical_address_length == 6 {
            let mut m = [0u8; 6];
            m.copy_from_slice(&a.physical_address[..6]);
            data.mac = MacAddr(m);
        }
        let mut u = a.first_unicast;
        while !u.is_null() {
            let ua = unsafe { &*u };
            u = ua.next;
            if let Some(addr) = unsafe { ip_of(ua.sockaddr) } {
                data.ips.push(IpNetwork { addr, prefix: ua.prefix_length });
            }
        }
        // Current limit: traffic counters (GetIfEntry2) are not read; interfaces and addresses are.
        out.insert(name, data);
    }
    out
}
