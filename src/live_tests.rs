//! Explicit opt-in only. Never log file contents, server address or the proxy egress IP.
use crate::{engine, import, model::*};
use anyhow::{Context, Result, ensure};
use std::{path::PathBuf, time::Duration};

#[test]
#[ignore = "requires ROXI_TEST_YAML and permission to send connectivity probes"]
fn verify_real_outbound() -> Result<()> {
    let path = PathBuf::from(std::env::var_os("ROXI_TEST_YAML").context("请设置 ROXI_TEST_YAML")?);
    let mut server = import::read_yaml(&path)?;
    // Test the UI's "use the server host" option without modifying the
    // supplied YAML, its CA or its certificate pin. Never retry automatically.
    if std::env::var_os("ROXI_TEST_HOST_SNI").as_deref() == Some(std::ffi::OsStr::new("1")) {
        server.sni = server.host.clone();
    }
    // Opt in separately to the same explicit certificate pin that can be
    // entered in the UI. Never replace a pin already present in a profile.
    if let Some(pin) = std::env::var_os("ROXI_TEST_CERT_SHA256") {
        ensure!(server.fingerprint.is_empty(), "配置已包含证书指纹");
        server.fingerprint = pin
            .into_string()
            .map_err(|_| anyhow::anyhow!("测试指纹格式无效"))?;
    }
    let s = Settings {
        server: Some(server),
        ..Default::default()
    }
    .normalized()?;
    let dir = tempfile::tempdir()?;
    eprintln!("Parsed server with TLS verification. Starting loopback only.");
    let mut core = engine::Core::start(dir.path(), &s)?;
    let (up0, down0, _) = core.stats()?;
    core.check_node()?;
    let client = reqwest::blocking::Client::builder()
        .no_proxy()
        .proxy(reqwest::Proxy::all(format!(
            "http://127.0.0.1:{}",
            core.port()
        ))?)
        .timeout(Duration::from_secs(12))
        .build()?;
    let mut global = s.clone();
    global.policy = Policy::Global;
    core.reload(&global)?;
    let response = client.get("https://www.gstatic.com/generate_204").send()?;
    ensure!(response.status().as_u16() == 204, "出口响应异常");
    std::thread::sleep(Duration::from_millis(400));
    let (up, down, active) = core.stats()?;
    ensure!(
        up.proxy > up0.proxy && down.proxy > down0.proxy,
        "未观察到双向流量"
    );
    ensure!(
        active.iter().any(|c| c.chain.contains("Hysteria")),
        "未观察到 HY2 链路"
    );
    eprintln!("HTTPS 204, Hysteria 2 chain and bidirectional counters verified.");
    core.reload(&s)?;
    core.stop();
    ensure!(!core.alive(), "核心未退出");
    Ok(())
}
