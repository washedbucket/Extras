//! Address resolution. Literal addresses resolve at once; host names go through the system resolver on the
//! blocking pool so no worker thread waits on DNS.

use crate::task::JoinHandle;
use std::future::Future;
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV4, SocketAddrV6};
use std::pin::Pin;
use std::task::{Context, Poll};

/// Something that names one or more socket addresses.
pub trait ToSocketAddrs {
    #[doc(hidden)]
    fn to_socket_addrs(&self) -> Resolve;
}

/// The pending result of a resolution.
#[doc(hidden)]
pub enum Resolve {
    Done(Option<io::Result<Vec<SocketAddr>>>),
    Pending(JoinHandle<io::Result<Vec<SocketAddr>>>),
}

impl Future for Resolve {
    type Output = io::Result<Vec<SocketAddr>>;
    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        match self.get_mut() {
            Resolve::Done(r) => Poll::Ready(r.take().expect("Resolve polled after completion")),
            Resolve::Pending(job) => Pin::new(job).poll(cx).map(|r| r.map_err(io::Error::from).and_then(|r| r)),
        }
    }
}

fn ready(addrs: Vec<SocketAddr>) -> Resolve {
    Resolve::Done(Some(Ok(addrs)))
}

fn lookup(host: String, port: Option<u16>) -> Resolve {
    Resolve::Pending(crate::task::spawn_blocking(move || match port {
        Some(port) => std::net::ToSocketAddrs::to_socket_addrs(&(host.as_str(), port)).map(Iterator::collect),
        None => std::net::ToSocketAddrs::to_socket_addrs(host.as_str()).map(Iterator::collect),
    }))
}

impl ToSocketAddrs for SocketAddr {
    fn to_socket_addrs(&self) -> Resolve {
        ready(vec![*self])
    }
}

impl ToSocketAddrs for SocketAddrV4 {
    fn to_socket_addrs(&self) -> Resolve {
        ready(vec![SocketAddr::V4(*self)])
    }
}

impl ToSocketAddrs for SocketAddrV6 {
    fn to_socket_addrs(&self) -> Resolve {
        ready(vec![SocketAddr::V6(*self)])
    }
}

impl ToSocketAddrs for (IpAddr, u16) {
    fn to_socket_addrs(&self) -> Resolve {
        ready(vec![SocketAddr::new(self.0, self.1)])
    }
}

impl ToSocketAddrs for (Ipv4Addr, u16) {
    fn to_socket_addrs(&self) -> Resolve {
        ready(vec![SocketAddr::new(IpAddr::V4(self.0), self.1)])
    }
}

impl ToSocketAddrs for (Ipv6Addr, u16) {
    fn to_socket_addrs(&self) -> Resolve {
        ready(vec![SocketAddr::new(IpAddr::V6(self.0), self.1)])
    }
}

impl ToSocketAddrs for (&str, u16) {
    fn to_socket_addrs(&self) -> Resolve {
        match self.0.parse::<IpAddr>() {
            Ok(ip) => ready(vec![SocketAddr::new(ip, self.1)]),
            Err(_) => lookup(self.0.to_string(), Some(self.1)),
        }
    }
}

impl ToSocketAddrs for (String, u16) {
    fn to_socket_addrs(&self) -> Resolve {
        (self.0.as_str(), self.1).to_socket_addrs()
    }
}

impl ToSocketAddrs for str {
    fn to_socket_addrs(&self) -> Resolve {
        match self.parse::<SocketAddr>() {
            Ok(addr) => ready(vec![addr]),
            Err(_) => lookup(self.to_string(), None),
        }
    }
}

impl ToSocketAddrs for String {
    fn to_socket_addrs(&self) -> Resolve {
        self.as_str().to_socket_addrs()
    }
}

impl ToSocketAddrs for [SocketAddr] {
    fn to_socket_addrs(&self) -> Resolve {
        ready(self.to_vec())
    }
}

impl ToSocketAddrs for Vec<SocketAddr> {
    fn to_socket_addrs(&self) -> Resolve {
        ready(self.clone())
    }
}

impl<T: ToSocketAddrs + ?Sized> ToSocketAddrs for &T {
    fn to_socket_addrs(&self) -> Resolve {
        (**self).to_socket_addrs()
    }
}

/// Resolves a host and port into socket addresses.
pub async fn lookup_host<T: ToSocketAddrs>(host: T) -> io::Result<impl Iterator<Item = SocketAddr>> {
    Ok(host.to_socket_addrs().await?.into_iter())
}

/// Tries each resolved address in turn with `f`, returning the first success or the last error.
pub(crate) async fn each_addr<A: ToSocketAddrs, T, F, Fut>(addr: A, mut f: F) -> io::Result<T>
where
    F: FnMut(SocketAddr) -> Fut,
    Fut: Future<Output = io::Result<T>>,
{
    let addrs = addr.to_socket_addrs().await?;
    let mut last = None;
    for a in addrs {
        match f(a).await {
            Ok(v) => return Ok(v),
            Err(e) => last = Some(e),
        }
    }
    Err(last.unwrap_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "could not resolve to any address")))
}
