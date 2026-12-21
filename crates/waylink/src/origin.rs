//! The origin of a URL: scheme, host and port for http(s)/ws(s)/ftp, an opaque one-off value for everything else.

use crate::{Host, Url};
use std::sync::atomic::{AtomicUsize, Ordering};

/// A URL's origin. Two opaque origins are only equal if they are the same value.
#[derive(PartialEq, Eq, Hash, Clone, Debug)]
pub enum Origin {
    Opaque(OpaqueOrigin),
    Tuple(String, Host<String>, u16),
}

#[derive(Eq, PartialEq, Hash, Clone, Debug)]
pub struct OpaqueOrigin(usize);

impl Origin {
    pub fn new_opaque() -> Origin {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        Origin::Opaque(OpaqueOrigin(COUNTER.fetch_add(1, Ordering::SeqCst)))
    }

    pub fn is_tuple(&self) -> bool {
        matches!(self, Origin::Tuple(..))
    }

    /// `scheme://host[:port]`, or `null` for an opaque origin.
    pub fn ascii_serialization(&self) -> String {
        match self {
            Origin::Opaque(_) => "null".to_owned(),
            Origin::Tuple(scheme, host, port) => {
                if crate::default_port(scheme) == Some(*port) {
                    format!("{scheme}://{host}")
                } else {
                    format!("{scheme}://{host}:{port}")
                }
            }
        }
    }

    /// Like `ascii_serialization`, with Punycode domains decoded.
    pub fn unicode_serialization(&self) -> String {
        match self {
            Origin::Tuple(scheme, Host::Domain(d), port) => {
                let host = crate::idna::domain_to_unicode(d);
                if crate::default_port(scheme) == Some(*port) {
                    format!("{scheme}://{host}")
                } else {
                    format!("{scheme}://{host}:{port}")
                }
            }
            other => other.ascii_serialization(),
        }
    }
}

pub(crate) fn url_origin(url: &Url) -> Origin {
    match url.scheme() {
        "blob" => match Url::parse(url.path()) {
            Ok(inner) if matches!(inner.scheme(), "http" | "https") => url_origin(&inner),
            _ => Origin::new_opaque(),
        },
        "ftp" | "http" | "https" | "ws" | "wss" => match (url.host(), url.port_or_known_default()) {
            (Some(host), Some(port)) => Origin::Tuple(url.scheme().to_owned(), host.to_owned(), port),
            _ => Origin::new_opaque(),
        },
        _ => Origin::new_opaque(),
    }
}
