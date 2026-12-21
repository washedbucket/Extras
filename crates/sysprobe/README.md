# sysinfo (Cascade's own)

A drop-in for the part of `sysinfo` 0.37 the workspace uses, with no outside crates. Linux reads /proc and /sys,
macOS uses sysctl, mach and libproc, the BSDs use sysctl, Windows uses Win32, all through my own FFI.

## Mirrored API

- `System`: `new`, `new_all`, `new_with_specifics`, `refresh_specifics`, `refresh_all`, `refresh_memory`,
  `refresh_memory_specifics`, `refresh_cpu_all`/`_usage`/`_frequency`/`_specifics`, `refresh_processes`,
  `refresh_processes_specifics`, `process`, `processes`, `processes_by_name`, `cpus`, `global_cpu_usage`,
  `total_memory`, `available_memory`, `free_memory`, `used_memory`, `total_swap`, `free_swap`, `used_swap`,
  `physical_core_count`, `uptime`, `boot_time`, `host_name`, `name`, `os_version`, `long_os_version`,
  `kernel_version`, `cpu_arch`.
- `Process`: `pid`, `parent`, `name`, `exe`, `cmd`, `cwd`, `memory`, `virtual_memory`, `cpu_usage`,
  `accumulated_cpu_time`, `start_time`, `run_time`, `status`, `kill`.
- `Cpu`: `cpu_usage`, `name`, `brand`, `vendor_id`, `frequency`.
- `Disks`/`Disk`: `new_with_refreshed_list`, `list`, `refresh`, `name`, `file_system`, `mount_point`,
  `total_space`, `available_space`, `is_removable`, `is_read_only`, `kind`.
- `Networks`/`NetworkData`: `new_with_refreshed_list`, `iter`, `refresh`, `ip_networks` (`IpNetwork { addr,
  prefix }`), `mac_address`, `received`, `transmitted`, `total_*`.
- `Pid`, `ProcessesToUpdate`, `ProcessRefreshKind`, `RefreshKind`, `MemoryRefreshKind`, `CpuRefreshKind`,
  `DiskRefreshKind`, `UpdateKind`, `ProcessStatus`, `DiskKind`, `MacAddr`, `MINIMUM_CPU_UPDATE_INTERVAL`.

## Known gaps

- BSD (`src/bsd.rs`: FreeBSD, NetBSD, OpenBSD, DragonFly): sysctl for everything, `getifaddrs` for interfaces and traffic
  counters (`if_data` byte offsets per system), `getfsstat` on FreeBSD and `df`/`mount` elsewhere. Written from each
  system's headers and only cross-compiled: FreeBSD and NetBSD with their real targets, OpenBSD and DragonFly (no
  prebuilt std) by compiling their code paths as NetBSD and FreeBSD with the `target_os` names swapped. Never run on a
  BSD, so struct offsets are unverified at runtime (DragonFly's `kinfo_proc` offsets and 1048-byte size were
  recomputed with a layout script from `sys/kinfo.h`). OpenBSD's executable path is a guess from argv[0] and PATH; its
  cmd/cwd, FreeBSD's cwd and DragonFly's paths come from sysctl. CPU frequency: NetBSD and DragonFly report the TSC
  (x86 only), others 0 if the system has no sysctl. `physical_core_count` is the logical count except on FreeBSD.
- macOS and Windows do not read a process's command line or working directory; macOS and Windows have no interface traffic counters.
- macOS reports every disk as SSD; Windows reports disk kind as unknown.
- Not mirrored: `Components` (temperatures), `Users`, `Groups`, process disk usage, environment, user ids.
