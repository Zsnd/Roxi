//! Rust-side validation and wire types for the authenticated routing controller.
//! The production decision engine runs inside the network core.
pub mod address;
mod memory;
pub use memory::Memory;
use serde::{Deserialize, Serialize};
use std::net::{IpAddr, SocketAddr};

// Retain the original implementation only as a differential test oracle.
#[cfg(any(test, feature = "reference"))]
mod reference;
#[cfg(any(test, feature = "reference"))]
pub use reference::{Delivery, Job, Lab, Report, assess, hint};

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Target {
    pub host: String,
    pub process: String,
}

fn valid_target(host: &str, process: &str) -> Option<Target> {
    if let Ok(addr) = host.parse::<SocketAddr>() {
        return endpoint(&addr.ip().to_string(), addr.port(), process);
    }
    if host.parse::<IpAddr>().is_err()
        && let Some((name, port)) = host.rsplit_once(':')
    {
        return endpoint(name, port.parse().ok()?, process);
    }
    endpoint(host, 443, process)
}

// Match the core's public-address filter even for records read from disk.
fn public_ip(ip: IpAddr) -> bool {
    let ip = ip.to_canonical();
    if let IpAddr::V6(v6) = ip
        && v6.segments()[0] >> 13 != 1
    {
        return false;
    }
    static RESERVED: std::sync::OnceLock<Vec<ipnet::IpNet>> = std::sync::OnceLock::new();
    !RESERVED
        .get_or_init(|| {
            address::LOCAL_NETS
                .iter()
                .copied()
                .chain([
                    "192.0.0.0/24",
                    "192.0.2.0/24",
                    "192.88.99.0/24",
                    "198.18.0.0/15",
                    "198.51.100.0/24",
                    "203.0.113.0/24",
                    "240.0.0.0/4",
                    "2001::/23",
                    "2001:db8::/32",
                    "2002::/16",
                    "3fff::/20",
                ])
                .map(|n| n.parse().unwrap())
                .collect()
        })
        .iter()
        .any(|n| n.contains(&ip))
}

/// Build a public target for traffic already selected by the caller for adaptive routing.
pub fn endpoint(host: &str, port: u16, process: &str) -> Option<Target> {
    if process.is_empty()
        || process == "未知"
        || process.len() > 32768
        || process.contains('\0')
        || port == 0
    {
        return None;
    }
    if let Ok(addr) = host.parse::<IpAddr>() {
        let ip = addr.to_canonical();
        return public_ip(ip).then(|| Target {
            host: if port == 443 {
                ip.to_string()
            } else {
                SocketAddr::new(ip, port).to_string()
            },
            process: process.to_owned(),
        });
    }
    if !matches!(port, 80 | 443) {
        return None;
    }
    let raw = host.trim();
    if raw.len() > 1024 || raw.chars().any(char::is_control) {
        return None;
    }
    let host = address::hostname(raw).ok()?;
    address::ensure_nonlocal(&host).ok()?;
    let (_, tld) = host.rsplit_once('.')?;
    if tld.bytes().all(|b| b.is_ascii_digit())
        || [
            "localhost",
            "local",
            "lan",
            "arpa",
            "internal",
            "localdomain",
            "home",
            "onion",
            "invalid",
            "test",
            "example",
        ]
        .iter()
        .any(|suffix| host == *suffix || host.ends_with(&format!(".{suffix}")))
    {
        return None;
    }
    Some(Target {
        host: if port == 443 {
            host
        } else {
            format!("{host}:{port}")
        },
        process: process.to_owned(),
    })
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Ok,
    Timeout,
    Reset,
    Changed,
    Passive,
    Unknown,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Outcome {
    pub status: Status,
    #[serde(default)]
    pub elapsed_ms: u32,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct Pair {
    pub generation: u64,
    pub direct: Outcome,
    pub hy2: Outcome,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Hint {
    #[default]
    Hold,
    Direct,
    Proxy,
    Unreliable,
}

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Advice {
    #[default]
    Hold,
    Direct,
    Proxy,
}

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Stage {
    Page,
    #[default]
    Small,
    Body,
    Download,
}

#[derive(Clone, Default, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Comparison {
    pub stage: Stage,
    pub direct_n: usize,
    pub proxy_n: usize,
    pub direct: u64,
    pub proxy: u64,
    pub family: String,
    pub advice: Advice,
}

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    #[default]
    Observe,
    Trial,
    Direct,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Choice {
    #[serde(flatten)]
    target: Target,
    slot: u64,
    mode: Mode,
    family: String,
    trial_id: u64,
    ttl_secs: u32,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct View {
    pub rechecking: bool,
    pub target: Target,
    pub mode: Mode,
    pub remaining: usize,
    pub tested: usize,
    pub direct_ok: usize,
    pub proxy_ok: usize,
    pub direct_ms: u64,
    pub proxy_ms: u64,
    pub hint: Hint,
    pub comparison: Comparison,
    pub advice: Advice,
    pub cooling: bool,
}
