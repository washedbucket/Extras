//! Cascade's own system information, mirroring the part of the `sysinfo` 0.37 API the workspace uses: memory,
//! processors, processes, disks and network interfaces on Linux (/proc and /sys), macOS (sysctl, mach, libproc),
//! FreeBSD, NetBSD and OpenBSD (sysctl) and Windows (Win32), through our own FFI.

use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::fmt;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

#[cfg(unix)]
mod ifaddrs;
#[cfg(any(target_os = "linux", target_os = "android"))]
#[path = "linux.rs"]
mod os;
#[cfg(any(target_os = "macos", target_os = "ios"))]
#[path = "macos.rs"]
mod os;
#[cfg(windows)]
#[path = "windows.rs"]
mod os;
#[cfg(any(target_os = "freebsd", target_os = "netbsd", target_os = "openbsd", target_os = "dragonfly"))]
#[path = "bsd.rs"]
mod os;

/// How long to wait between two CPU refreshes for a meaningful usage reading.
pub const MINIMUM_CPU_UPDATE_INTERVAL: Duration = Duration::from_millis(200);

/// Whether this platform is supported (always true where the crate builds).
pub const IS_SUPPORTED_SYSTEM: bool = true;

/// A process id.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct Pid(u32);

impl Pid {
    pub fn from_u32(pid: u32) -> Pid {
        Pid(pid)
    }

    pub fn as_u32(self) -> u32 {
        self.0
    }
}

impl From<usize> for Pid {
    fn from(v: usize) -> Pid {
        Pid(v as u32)
    }
}

impl From<u32> for Pid {
    fn from(v: u32) -> Pid {
        Pid(v)
    }
}

impl From<Pid> for usize {
    fn from(p: Pid) -> usize {
        p.0 as usize
    }
}

impl From<Pid> for u32 {
    fn from(p: Pid) -> u32 {
        p.0
    }
}

impl std::str::FromStr for Pid {
    type Err = std::num::ParseIntError;
    fn from_str(s: &str) -> Result<Pid, Self::Err> {
        s.parse().map(Pid)
    }
}

impl fmt::Display for Pid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

/// Which processes `refresh_processes` looks at.
#[derive(Clone, Copy, Debug)]
pub enum ProcessesToUpdate<'a> {
    All,
    Some(&'a [Pid]),
}

/// When a refresh should read a value that is costly to read.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum UpdateKind {
    #[default]
    Never,
    Always,
    OnlyIfNotSet,
}

impl UpdateKind {
    fn wanted(self, set: bool) -> bool {
        match self {
            UpdateKind::Never => false,
            UpdateKind::Always => true,
            UpdateKind::OnlyIfNotSet => !set,
        }
    }
}

macro_rules! flags {
    ($name:ident { $($field:ident: $with:ident $without:ident),* $(,)? }) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
        pub struct $name { $($field: bool),* }
        impl $name {
            pub fn nothing() -> Self { Self::default() }
            pub fn new() -> Self { Self::default() }
            pub fn everything() -> Self { Self { $($field: true),* } }
            $(
                pub fn $field(&self) -> bool { self.$field }
                pub fn $with(mut self) -> Self { self.$field = true; self }
                pub fn $without(mut self) -> Self { self.$field = false; self }
            )*
        }
    };
}

flags!(MemoryRefreshKind { ram: with_ram without_ram, swap: with_swap without_swap });
flags!(CpuRefreshKind { cpu_usage: with_cpu_usage without_cpu_usage, frequency: with_frequency without_frequency });
flags!(DiskRefreshKind { kind: with_kind without_kind, storage: with_storage without_storage, io_usage: with_io_usage without_io_usage });

/// What to read about each process.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct ProcessRefreshKind {
    cpu: bool,
    memory: bool,
    disk_usage: bool,
    exe: UpdateKind,
    cmd: UpdateKind,
    cwd: UpdateKind,
    environ: UpdateKind,
    user: UpdateKind,
}

impl ProcessRefreshKind {
    pub fn nothing() -> Self {
        Self::default()
    }

    pub fn new() -> Self {
        Self::default()
    }

    pub fn everything() -> Self {
        ProcessRefreshKind {
            cpu: true,
            memory: true,
            disk_usage: true,
            exe: UpdateKind::OnlyIfNotSet,
            cmd: UpdateKind::OnlyIfNotSet,
            cwd: UpdateKind::OnlyIfNotSet,
            environ: UpdateKind::OnlyIfNotSet,
            user: UpdateKind::OnlyIfNotSet,
        }
    }

    pub fn with_cpu(mut self) -> Self {
        self.cpu = true;
        self
    }

    pub fn without_cpu(mut self) -> Self {
        self.cpu = false;
        self
    }

    pub fn with_memory(mut self) -> Self {
        self.memory = true;
        self
    }

    pub fn without_memory(mut self) -> Self {
        self.memory = false;
        self
    }

    pub fn with_disk_usage(mut self) -> Self {
        self.disk_usage = true;
        self
    }

    pub fn with_exe(mut self, kind: UpdateKind) -> Self {
        self.exe = kind;
        self
    }

    pub fn with_cmd(mut self, kind: UpdateKind) -> Self {
        self.cmd = kind;
        self
    }

    pub fn with_cwd(mut self, kind: UpdateKind) -> Self {
        self.cwd = kind;
        self
    }

    pub fn with_environ(mut self, kind: UpdateKind) -> Self {
        self.environ = kind;
        self
    }

    pub fn with_user(mut self, kind: UpdateKind) -> Self {
        self.user = kind;
        self
    }

    pub fn cpu(&self) -> bool {
        self.cpu
    }

    pub fn memory(&self) -> bool {
        self.memory
    }
}

/// What `System::new_with_specifics` and `refresh_specifics` read.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct RefreshKind {
    memory: Option<MemoryRefreshKind>,
    cpu: Option<CpuRefreshKind>,
    processes: Option<ProcessRefreshKind>,
}

impl RefreshKind {
    pub fn nothing() -> Self {
        Self::default()
    }

    pub fn new() -> Self {
        Self::default()
    }

    pub fn everything() -> Self {
        RefreshKind {
            memory: Some(MemoryRefreshKind::everything()),
            cpu: Some(CpuRefreshKind::everything()),
            processes: Some(ProcessRefreshKind::everything()),
        }
    }

    pub fn with_memory(mut self, kind: MemoryRefreshKind) -> Self {
        self.memory = Some(kind);
        self
    }

    pub fn with_cpu(mut self, kind: CpuRefreshKind) -> Self {
        self.cpu = Some(kind);
        self
    }

    pub fn with_processes(mut self, kind: ProcessRefreshKind) -> Self {
        self.processes = Some(kind);
        self
    }

    pub fn memory(&self) -> Option<MemoryRefreshKind> {
        self.memory
    }

    pub fn cpu(&self) -> Option<CpuRefreshKind> {
        self.cpu
    }

    pub fn processes(&self) -> Option<ProcessRefreshKind> {
        self.processes
    }
}

/// Memory figures in bytes.
#[derive(Default, Clone, Copy, Debug)]
pub(crate) struct Mem {
    pub total: u64,
    pub available: u64,
    pub free: u64,
    pub swap_total: u64,
    pub swap_free: u64,
}

/// Busy and total time of one processor (or all of them), in any unit; only differences are used.
#[derive(Default, Clone, Copy, Debug)]
pub(crate) struct Ticks {
    pub busy: u64,
    pub total: u64,
}

fn usage(before: Ticks, after: Ticks) -> f32 {
    let total = after.total.saturating_sub(before.total);
    if total == 0 {
        return 0.0;
    }
    (after.busy.saturating_sub(before.busy) as f64 * 100.0 / total as f64).clamp(0.0, 100.0) as f32
}

/// One processor.
#[derive(Clone, Debug, Default)]
pub struct Cpu {
    name: String,
    brand: String,
    vendor_id: String,
    frequency: u64,
    usage: f32,
    ticks: Ticks,
}

impl Cpu {
    pub fn cpu_usage(&self) -> f32 {
        self.usage
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn brand(&self) -> &str {
        &self.brand
    }

    pub fn vendor_id(&self) -> &str {
        &self.vendor_id
    }

    /// Current frequency in MHz, or 0 where the system does not report it.
    pub fn frequency(&self) -> u64 {
        self.frequency
    }
}

/// What the OS layer reports for one process.
#[derive(Default, Clone, Debug)]
pub(crate) struct ProcInfo {
    pub parent: Option<u32>,
    pub name: OsString,
    pub exe: Option<PathBuf>,
    pub cmd: Vec<OsString>,
    pub cwd: Option<PathBuf>,
    pub memory: u64,
    pub virtual_memory: u64,
    /// User plus system time in milliseconds.
    pub cpu_ms: u64,
    /// Seconds since the Unix epoch.
    pub start_time: u64,
    pub status: ProcessStatus,
}

/// What a process is doing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum ProcessStatus {
    Idle,
    #[default]
    Run,
    Sleep,
    Stop,
    Zombie,
    Tracing,
    Dead,
    Wakekill,
    Waking,
    Parked,
    LockBlocked,
    UninterruptibleDiskSleep,
    Unknown(u32),
}

impl fmt::Display for ProcessStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ProcessStatus::Unknown(n) => write!(f, "Unknown({n})"),
            other => write!(f, "{other:?}"),
        }
    }
}

/// One process, as of the last refresh that included it.
#[derive(Clone, Debug)]
pub struct Process {
    pid: Pid,
    info: ProcInfo,
    cpu_usage: f32,
    sampled: Instant,
    updated: bool,
}

impl Process {
    pub fn pid(&self) -> Pid {
        self.pid
    }

    pub fn parent(&self) -> Option<Pid> {
        self.info.parent.map(Pid)
    }

    pub fn name(&self) -> &OsStr {
        &self.info.name
    }

    pub fn exe(&self) -> Option<&Path> {
        self.info.exe.as_deref()
    }

    pub fn cmd(&self) -> &[OsString] {
        &self.info.cmd
    }

    pub fn cwd(&self) -> Option<&Path> {
        self.info.cwd.as_deref()
    }

    /// Resident memory in bytes.
    pub fn memory(&self) -> u64 {
        self.info.memory
    }

    /// Virtual memory in bytes.
    pub fn virtual_memory(&self) -> u64 {
        self.info.virtual_memory
    }

    /// Processor use since the previous refresh, in percent of one core (so it can exceed 100).
    pub fn cpu_usage(&self) -> f32 {
        self.cpu_usage
    }

    /// Total processor time in milliseconds.
    pub fn accumulated_cpu_time(&self) -> u64 {
        self.info.cpu_ms
    }

    pub fn start_time(&self) -> u64 {
        self.info.start_time
    }

    pub fn run_time(&self) -> u64 {
        now_secs().saturating_sub(self.info.start_time)
    }

    pub fn status(&self) -> ProcessStatus {
        self.info.status
    }

    /// Sends SIGKILL (Unix) or terminates the process (Windows).
    pub fn kill(&self) -> bool {
        os::kill(self.pid.0)
    }
}

fn now_secs() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// Memory, processors and processes. Each part is read only when refreshed.
pub struct System {
    mem: Mem,
    cpus: Vec<Cpu>,
    global: Cpu,
    processes: HashMap<Pid, Process>,
}

impl Default for System {
    fn default() -> Self {
        System::new()
    }
}

impl fmt::Debug for System {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("System")
            .field("total_memory", &self.mem.total)
            .field("cpus", &self.cpus.len())
            .field("processes", &self.processes.len())
            .finish()
    }
}

impl System {
    pub fn new() -> System {
        System { mem: Mem::default(), cpus: Vec::new(), global: Cpu::default(), processes: HashMap::new() }
    }

    pub fn new_all() -> System {
        System::new_with_specifics(RefreshKind::everything())
    }

    pub fn new_with_specifics(kind: RefreshKind) -> System {
        let mut s = System::new();
        s.refresh_specifics(kind);
        s
    }

    pub fn refresh_specifics(&mut self, kind: RefreshKind) {
        if let Some(m) = kind.memory {
            self.refresh_memory_specifics(m);
        }
        if let Some(c) = kind.cpu {
            self.refresh_cpu_specifics(c);
        }
        if let Some(p) = kind.processes {
            self.refresh_processes_specifics(ProcessesToUpdate::All, true, p);
        }
    }

    pub fn refresh_all(&mut self) {
        self.refresh_specifics(RefreshKind::everything());
    }

    pub fn refresh_memory(&mut self) {
        self.refresh_memory_specifics(MemoryRefreshKind::everything());
    }

    pub fn refresh_memory_specifics(&mut self, kind: MemoryRefreshKind) {
        if !kind.ram && !kind.swap {
            return;
        }
        let m = os::memory();
        if kind.ram {
            self.mem.total = m.total;
            self.mem.available = m.available;
            self.mem.free = m.free;
        }
        if kind.swap {
            self.mem.swap_total = m.swap_total;
            self.mem.swap_free = m.swap_free;
        }
    }

    pub fn refresh_cpu_all(&mut self) {
        self.refresh_cpu_specifics(CpuRefreshKind::everything());
    }

    pub fn refresh_cpu_usage(&mut self) {
        self.refresh_cpu_specifics(CpuRefreshKind::nothing().with_cpu_usage());
    }

    pub fn refresh_cpu_frequency(&mut self) {
        self.refresh_cpu_specifics(CpuRefreshKind::nothing().with_frequency());
    }

    pub fn refresh_cpu_list(&mut self, kind: CpuRefreshKind) {
        self.cpus.clear();
        self.refresh_cpu_specifics(kind);
    }

    pub fn refresh_cpu_specifics(&mut self, kind: CpuRefreshKind) {
        if self.cpus.is_empty() {
            self.cpus = os::cpu_info()
                .into_iter()
                .map(|(name, brand, vendor_id, frequency)| Cpu { name, brand, vendor_id, frequency, ..Cpu::default() })
                .collect();
            self.global.name = "Total CPU".into();
        }
        if kind.frequency {
            for (cpu, (_, _, _, f)) in self.cpus.iter_mut().zip(os::cpu_info()) {
                cpu.frequency = f;
            }
        }
        if kind.cpu_usage {
            let (global, each) = os::cpu_ticks();
            self.global.usage = usage(self.global.ticks, global);
            self.global.ticks = global;
            for (cpu, t) in self.cpus.iter_mut().zip(each) {
                cpu.usage = usage(cpu.ticks, t);
                cpu.ticks = t;
            }
        }
    }

    /// Refreshes the chosen processes and returns how many were updated. With `remove_dead_processes`, processes
    /// that are gone leave the list.
    pub fn refresh_processes(&mut self, which: ProcessesToUpdate<'_>, remove_dead_processes: bool) -> usize {
        let kind = ProcessRefreshKind::nothing().with_memory().with_cpu().with_exe(UpdateKind::OnlyIfNotSet);
        self.refresh_processes_specifics(which, remove_dead_processes, kind)
    }

    pub fn refresh_processes_specifics(
        &mut self,
        which: ProcessesToUpdate<'_>,
        remove_dead_processes: bool,
        kind: ProcessRefreshKind,
    ) -> usize {
        let pids: Vec<Pid> = match which {
            ProcessesToUpdate::All => os::pids().into_iter().map(Pid).collect(),
            ProcessesToUpdate::Some(list) => list.to_vec(),
        };
        let now = Instant::now();
        let table = os::table();
        let mut count = 0;
        for p in self.processes.values_mut() {
            p.updated = false;
        }
        for pid in &pids {
            let had_exe = self.processes.get(pid).is_some_and(|p| p.info.exe.is_some());
            let had_cmd = self.processes.get(pid).is_some_and(|p| !p.info.cmd.is_empty());
            let want =
                os::Want { exe: kind.exe.wanted(had_exe), cmd: kind.cmd.wanted(had_cmd), cwd: kind.cwd.wanted(false) };
            match os::process(pid.0, want, &table) {
                Some(mut info) => {
                    count += 1;
                    match self.processes.get_mut(pid) {
                        Some(p) => {
                            let elapsed = now.duration_since(p.sampled).as_secs_f64();
                            if kind.cpu && elapsed > 0.0 {
                                p.cpu_usage =
                                    ((info.cpu_ms.saturating_sub(p.info.cpu_ms)) as f64 / 10.0 / elapsed) as f32;
                            }
                            if info.exe.is_none() {
                                info.exe = p.info.exe.take();
                            }
                            if info.cmd.is_empty() {
                                info.cmd = std::mem::take(&mut p.info.cmd);
                            }
                            p.info = info;
                            p.sampled = now;
                            p.updated = true;
                        }
                        None => {
                            self.processes
                                .insert(*pid, Process { pid: *pid, info, cpu_usage: 0.0, sampled: now, updated: true });
                        }
                    }
                }
                None => {
                    if remove_dead_processes {
                        self.processes.remove(pid);
                    }
                }
            }
        }
        if remove_dead_processes && matches!(which, ProcessesToUpdate::All) {
            self.processes.retain(|_, p| p.updated);
        }
        count
    }

    pub fn process(&self, pid: Pid) -> Option<&Process> {
        self.processes.get(&pid)
    }

    pub fn processes(&self) -> &HashMap<Pid, Process> {
        &self.processes
    }

    pub fn processes_by_name<'a: 'b, 'b>(&'a self, name: &'b OsStr) -> impl Iterator<Item = &'a Process> + 'b {
        let needle = name.to_string_lossy().into_owned();
        self.processes.values().filter(move |p| p.info.name.to_string_lossy().contains(&needle))
    }

    pub fn cpus(&self) -> &[Cpu] {
        &self.cpus
    }

    pub fn global_cpu_usage(&self) -> f32 {
        self.global.usage
    }

    pub fn total_memory(&self) -> u64 {
        self.mem.total
    }

    pub fn available_memory(&self) -> u64 {
        self.mem.available
    }

    pub fn free_memory(&self) -> u64 {
        self.mem.free
    }

    pub fn used_memory(&self) -> u64 {
        self.mem.total.saturating_sub(self.mem.available)
    }

    pub fn total_swap(&self) -> u64 {
        self.mem.swap_total
    }

    pub fn free_swap(&self) -> u64 {
        self.mem.swap_free
    }

    pub fn used_swap(&self) -> u64 {
        self.mem.swap_total.saturating_sub(self.mem.swap_free)
    }

    pub fn physical_core_count() -> Option<usize> {
        os::physical_core_count()
    }

    pub fn uptime() -> u64 {
        now_secs().saturating_sub(os::boot_time())
    }

    pub fn boot_time() -> u64 {
        os::boot_time()
    }

    pub fn host_name() -> Option<String> {
        os::host_name()
    }

    pub fn name() -> Option<String> {
        Some(os::NAME.to_string())
    }

    pub fn os_version() -> Option<String> {
        os::os_version()
    }

    pub fn long_os_version() -> Option<String> {
        os::os_version().map(|v| format!("{} {v}", os::NAME))
    }

    pub fn kernel_version() -> Option<String> {
        os::kernel_version()
    }

    pub fn cpu_arch() -> String {
        std::env::consts::ARCH.to_string()
    }
}

/// Whether a disk spins.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiskKind {
    HDD,
    SSD,
    Unknown(isize),
}

impl fmt::Display for DiskKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DiskKind::HDD => f.write_str("HDD"),
            DiskKind::SSD => f.write_str("SSD"),
            DiskKind::Unknown(n) => write!(f, "Unknown({n})"),
        }
    }
}

/// One mounted file system.
#[derive(Clone, Debug)]
pub struct Disk {
    pub(crate) name: OsString,
    pub(crate) file_system: OsString,
    pub(crate) mount_point: PathBuf,
    pub(crate) total_space: u64,
    pub(crate) available_space: u64,
    pub(crate) removable: bool,
    pub(crate) read_only: bool,
    pub(crate) kind: DiskKind,
}

impl Disk {
    pub fn name(&self) -> &OsStr {
        &self.name
    }

    pub fn file_system(&self) -> &OsStr {
        &self.file_system
    }

    pub fn mount_point(&self) -> &Path {
        &self.mount_point
    }

    pub fn total_space(&self) -> u64 {
        self.total_space
    }

    pub fn available_space(&self) -> u64 {
        self.available_space
    }

    pub fn is_removable(&self) -> bool {
        self.removable
    }

    pub fn is_read_only(&self) -> bool {
        self.read_only
    }

    pub fn kind(&self) -> DiskKind {
        self.kind
    }

    pub fn refresh(&mut self) -> bool {
        match os::disks().into_iter().find(|d| d.mount_point == self.mount_point) {
            Some(d) => {
                self.total_space = d.total_space;
                self.available_space = d.available_space;
                true
            }
            None => false,
        }
    }
}

/// The mounted file systems.
#[derive(Clone, Debug, Default)]
pub struct Disks {
    list: Vec<Disk>,
}

impl Disks {
    pub fn new() -> Disks {
        Disks::default()
    }

    pub fn new_with_refreshed_list() -> Disks {
        Disks { list: os::disks() }
    }

    pub fn new_with_refreshed_list_specifics(_kind: DiskRefreshKind) -> Disks {
        Disks::new_with_refreshed_list()
    }

    pub fn list(&self) -> &[Disk] {
        &self.list
    }

    pub fn list_mut(&mut self) -> &mut [Disk] {
        &mut self.list
    }

    /// Re-reads the list; `remove_not_listed_disks` is accepted for API parity (the list is always rebuilt).
    pub fn refresh(&mut self, _remove_not_listed_disks: bool) {
        self.list = os::disks();
    }
}

impl std::ops::Deref for Disks {
    type Target = [Disk];
    fn deref(&self) -> &[Disk] {
        &self.list
    }
}

/// An address with its prefix length.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct IpNetwork {
    pub addr: IpAddr,
    pub prefix: u8,
}

impl fmt::Display for IpNetwork {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.addr, self.prefix)
    }
}

/// A hardware address.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub struct MacAddr(pub [u8; 6]);

impl MacAddr {
    pub const UNSPECIFIED: MacAddr = MacAddr([0; 6]);

    pub fn is_unspecified(&self) -> bool {
        self.0 == [0; 6]
    }
}

impl fmt::Display for MacAddr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let d = self.0;
        write!(f, "{:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}", d[0], d[1], d[2], d[3], d[4], d[5])
    }
}

/// One network interface.
#[derive(Clone, Debug, Default)]
pub struct NetworkData {
    pub(crate) mac: MacAddr,
    pub(crate) ips: Vec<IpNetwork>,
    pub(crate) rx: u64,
    pub(crate) tx: u64,
    rx_before: u64,
    tx_before: u64,
}

impl NetworkData {
    pub fn mac_address(&self) -> MacAddr {
        self.mac
    }

    pub fn ip_networks(&self) -> &[IpNetwork] {
        &self.ips
    }

    pub fn total_received(&self) -> u64 {
        self.rx
    }

    pub fn total_transmitted(&self) -> u64 {
        self.tx
    }

    pub fn received(&self) -> u64 {
        self.rx.saturating_sub(self.rx_before)
    }

    pub fn transmitted(&self) -> u64 {
        self.tx.saturating_sub(self.tx_before)
    }
}

/// The network interfaces, keyed by name.
#[derive(Clone, Debug, Default)]
pub struct Networks {
    map: HashMap<String, NetworkData>,
}

impl Networks {
    pub fn new() -> Networks {
        Networks::default()
    }

    pub fn new_with_refreshed_list() -> Networks {
        let mut n = Networks::new();
        n.refresh(true);
        n
    }

    pub fn list(&self) -> &HashMap<String, NetworkData> {
        &self.map
    }

    pub fn iter(&self) -> std::collections::hash_map::Iter<'_, String, NetworkData> {
        self.map.iter()
    }

    pub fn refresh(&mut self, remove_not_listed_interfaces: bool) {
        let fresh = os::networks();
        if remove_not_listed_interfaces {
            self.map.retain(|name, _| fresh.contains_key(name));
        }
        for (name, data) in fresh {
            let entry = self.map.entry(name).or_default();
            entry.rx_before = if entry.rx == 0 { data.rx } else { entry.rx };
            entry.tx_before = if entry.tx == 0 { data.tx } else { entry.tx };
            entry.rx = data.rx;
            entry.tx = data.tx;
            entry.mac = data.mac;
            entry.ips = data.ips;
        }
    }
}

impl std::ops::Deref for Networks {
    type Target = HashMap<String, NetworkData>;
    fn deref(&self) -> &Self::Target {
        &self.map
    }
}

impl<'a> IntoIterator for &'a Networks {
    type Item = (&'a String, &'a NetworkData);
    type IntoIter = std::collections::hash_map::Iter<'a, String, NetworkData>;
    fn into_iter(self) -> Self::IntoIter {
        self.map.iter()
    }
}

/// Turns a netmask into a prefix length.
#[cfg(unix)]
pub(crate) fn prefix_of(mask: &[u8]) -> u8 {
    mask.iter().map(|b| b.count_ones() as u8).sum()
}

/// The processor brand from CPUID, on x86.
#[allow(dead_code)]
pub(crate) fn cpuid_brand() -> Option<(String, String)> {
    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    {
        #[cfg(target_arch = "x86")]
        use std::arch::x86::__cpuid;
        #[cfg(target_arch = "x86_64")]
        use std::arch::x86_64::__cpuid;
        // CPUID is always present on the x86 targets Rust supports; older compilers still mark it unsafe.
        #[allow(unused_unsafe)]
        let cpuid = |leaf: u32| unsafe { __cpuid(leaf) };
        let vendor = {
            let r = cpuid(0);
            let mut v = Vec::new();
            for word in [r.ebx, r.edx, r.ecx] {
                v.extend_from_slice(&word.to_le_bytes());
            }
            String::from_utf8_lossy(&v).trim().to_string()
        };
        if cpuid(0x8000_0000).eax < 0x8000_0004 {
            return Some((String::new(), vendor));
        }
        let mut b = Vec::new();
        for leaf in 0x8000_0002u32..=0x8000_0004 {
            let r = cpuid(leaf);
            for word in [r.eax, r.ebx, r.ecx, r.edx] {
                b.extend_from_slice(&word.to_le_bytes());
            }
        }
        let brand = String::from_utf8_lossy(&b).trim_matches(char::from(0)).trim().to_string();
        Some((brand, vendor))
    }
    #[cfg(not(any(target_arch = "x86", target_arch = "x86_64")))]
    None
}
