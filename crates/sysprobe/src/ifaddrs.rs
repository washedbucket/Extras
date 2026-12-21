//! Network interfaces on Unix through getifaddrs: addresses with prefix lengths and hardware addresses.

use crate::{IpNetwork, MacAddr, NetworkData, prefix_of};
use std::collections::HashMap;
use std::ffi::CStr;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::os::raw::{c_char, c_int, c_uint, c_void};

#[repr(C)]
struct IfAddrs {
    next: *mut IfAddrs,
    name: *const c_char,
    flags: c_uint,
    addr: *const u8,
    netmask: *const u8,
    dstaddr: *const u8,
    data: *mut c_void,
}

unsafe extern "C" {
    fn getifaddrs(out: *mut *mut IfAddrs) -> c_int;
    fn freeifaddrs(list: *mut IfAddrs);
}

#[cfg(any(target_os = "linux", target_os = "android"))]
mod family {
    pub const INET6: u8 = 10;
    /// AF_PACKET
    pub const LINK: u8 = 17;
}
#[cfg(any(target_os = "macos", target_os = "ios"))]
mod family {
    pub const INET6: u8 = 30;
    /// AF_LINK
    pub const LINK: u8 = 18;
}
#[cfg(any(target_os = "freebsd", target_os = "dragonfly"))]
mod family {
    pub const INET6: u8 = 28;
    pub const LINK: u8 = 18;
}
#[cfg(any(target_os = "netbsd", target_os = "openbsd"))]
mod family {
    pub const INET6: u8 = 24;
    pub const LINK: u8 = 18;
}

/// Byte offsets of `ifi_ibytes` and `ifi_obytes` inside `struct if_data` (from each system's net/if.h). 64-bit
/// counters on FreeBSD, NetBSD and OpenBSD; read from the AF_LINK entry's `ifa_data`.
#[cfg(any(target_os = "freebsd", target_os = "openbsd"))]
const IF_BYTES: Option<(usize, usize)> = Some((64, 72));
#[cfg(target_os = "netbsd")]
const IF_BYTES: Option<(usize, usize)> = Some((72, 80));
/// DragonFly's counters are u_long after six bytes, mtu, metric and link state, each a u_long, and a u64 baudrate.
#[cfg(target_os = "dragonfly")]
const IF_BYTES: Option<(usize, usize)> = Some((80, 88));
#[cfg(not(any(target_os = "freebsd", target_os = "openbsd", target_os = "netbsd", target_os = "dragonfly")))]
const IF_BYTES: Option<(usize, usize)> = None;

/// The address family: a two-byte field on Linux, the second byte on BSD (after the length byte).
unsafe fn family_of(sa: *const u8) -> u8 {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    return unsafe { u16::from_ne_bytes([*sa, *sa.add(1)]) as u8 };
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    return unsafe { *sa.add(1) };
}

unsafe fn ip_of(sa: *const u8) -> Option<(IpAddr, Vec<u8>)> {
    unsafe {
        match family_of(sa) {
            2 => {
                let b = std::slice::from_raw_parts(sa.add(4), 4);
                Some((IpAddr::V4(Ipv4Addr::new(b[0], b[1], b[2], b[3])), b.to_vec()))
            }
            f if f == family::INET6 => {
                let b = std::slice::from_raw_parts(sa.add(8), 16);
                let mut a = [0u8; 16];
                a.copy_from_slice(b);
                Some((IpAddr::V6(Ipv6Addr::from(a)), b.to_vec()))
            }
            _ => None,
        }
    }
}

unsafe fn mac_of(sa: *const u8) -> Option<MacAddr> {
    unsafe {
        #[cfg(any(target_os = "linux", target_os = "android"))]
        let (len, at) = (*sa.add(11) as usize, sa.add(12));
        #[cfg(not(any(target_os = "linux", target_os = "android")))]
        let (len, at) = (*sa.add(6) as usize, sa.add(8 + *sa.add(5) as usize));
        if len != 6 {
            return None;
        }
        let mut m = [0u8; 6];
        m.copy_from_slice(std::slice::from_raw_parts(at, 6));
        Some(MacAddr(m))
    }
}

pub(crate) fn interfaces() -> HashMap<String, NetworkData> {
    let mut out: HashMap<String, NetworkData> = HashMap::new();
    let mut list: *mut IfAddrs = std::ptr::null_mut();
    if unsafe { getifaddrs(&mut list) } != 0 {
        return out;
    }
    let mut cur = list;
    while !cur.is_null() {
        let entry = unsafe { &*cur };
        cur = entry.next;
        if entry.name.is_null() {
            continue;
        }
        let name = unsafe { CStr::from_ptr(entry.name) }.to_string_lossy().into_owned();
        let data = out.entry(name).or_default();
        if entry.addr.is_null() {
            continue;
        }
        unsafe {
            if family_of(entry.addr) == family::LINK {
                if let Some(mac) = mac_of(entry.addr) {
                    data.mac = mac;
                }
                if let (Some((rx, tx)), false) = (IF_BYTES, entry.data.is_null()) {
                    let p = entry.data as *const u8;
                    data.rx = std::ptr::read_unaligned(p.add(rx) as *const u64);
                    data.tx = std::ptr::read_unaligned(p.add(tx) as *const u64);
                }
            } else if let Some((addr, _)) = ip_of(entry.addr) {
                let prefix = if entry.netmask.is_null() { 0 } else { ip_of_mask(entry.netmask, addr) };
                data.ips.push(IpNetwork { addr, prefix });
            }
        }
    }
    unsafe { freeifaddrs(list) };
    out
}

/// Some systems leave the netmask's family unset, so read it by the address's family.
unsafe fn ip_of_mask(mask: *const u8, addr: IpAddr) -> u8 {
    unsafe {
        match addr {
            IpAddr::V4(_) => prefix_of(std::slice::from_raw_parts(mask.add(4), 4)),
            IpAddr::V6(_) => prefix_of(std::slice::from_raw_parts(mask.add(8), 16)),
        }
    }
}
