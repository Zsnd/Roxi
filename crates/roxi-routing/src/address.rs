//! Address validation shared by application rules and the routing engine.
use anyhow::{Result, bail, ensure};

pub const LOCAL_SUFFIXES: &[&str] = &["localhost", "lan", "local", "home.arpa"];
pub const LOCAL_NETS: &[&str] = &[
    "0.0.0.0/8",
    "10.0.0.0/8",
    "100.64.0.0/10",
    "127.0.0.0/8",
    "169.254.0.0/16",
    "172.16.0.0/12",
    "192.168.0.0/16",
    "224.0.0.0/4",
    "255.255.255.255/32",
    "::/128",
    "::1/128",
    "fe80::/10",
    "fc00::/7",
    "ff00::/8",
];

pub fn hostname(input: &str) -> Result<String> {
    let raw = input.trim().strip_suffix('.').unwrap_or(input.trim());
    ensure!(
        !raw.is_empty() && !raw.contains(['/', ':', '\\', '@', '%', '?', '#', '*', ',', '[', ']']),
        "请填写有效域名，不含协议、端口或路径"
    );
    let domain = match url::Host::parse(raw) {
        Ok(url::Host::Domain(s)) => s,
        _ => bail!("请输入有效域名"),
    };
    ensure!(
        domain.len() <= 253
            && domain.split('.').all(|s| !s.is_empty()
                && s.len() <= 63
                && !s.starts_with('-')
                && !s.ends_with('-')
                && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')),
        "域名格式有误"
    );
    Ok(domain)
}

pub fn ensure_nonlocal(host: &str) -> Result<()> {
    ensure!(
        !LOCAL_SUFFIXES
            .iter()
            .any(|tail| host == *tail || host.ends_with(&format!(".{tail}"))),
        "本地域名始终直连，无需设置规则"
    );
    Ok(())
}
