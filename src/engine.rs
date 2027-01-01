//! Private Mihomo controller. All network calls are blocking and belong on
//! the application worker, never the CPUI thread.
mod config;
mod process;
mod routing;
mod rules;
#[cfg(test)]
mod tests;

use crate::model::{Capture, Connection, Exit, NodeHealth, Policy, Settings};
use crate::traffic::{Split, Stats};
use anyhow::{Context, Result, bail, ensure};
use process::Managed;
use reqwest::{
    StatusCode,
    blocking::{Client, RequestBuilder},
    redirect::Policy as RedirectPolicy,
};
pub(crate) use routing::RouteStep;
pub use rules::{last_publication, last_update, rules_version, update_rules};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::Read,
    net::{Ipv4Addr, TcpListener, UdpSocket},
    path::{Path, PathBuf},
    thread::sleep,
    time::{Duration, Instant},
};
use tempfile::TempDir;
use uuid::Uuid;

pub(crate) const RULE_COUNT: usize = rules::PROVIDERS.len();

const EXE_HASH: &str = "03917a8bd1841813cb6ab4a1ef32a9c3e2cbb457db1d2338a47bc0a6f1c135ab";
const DLL_HASH: &str = "e5da8447dc2c320edc0fc52fa01885c103de8c118481f683643cacc3220dafce";
// Same target as v2rayN's default real connection test. Never use a URL
// taken from an imported profile or an earlier version's settings.
const EXIT_TEST_URL: &str = "https://www.google.com/generate_204";

#[derive(Debug, PartialEq, Eq)]
pub enum ExitTestError {
    Timeout,
    Failed,
}

#[derive(serde::Deserialize)]
struct HealthReply {
    current: bool,
    fresh: bool,
    reconnected: bool,
    fresh_ms: u64,
}

impl HealthReply {
    fn outcome(self) -> NodeHealth {
        match (self.current, self.fresh, self.reconnected) {
            (true, true, false) => NodeHealth::Healthy(self.fresh_ms),
            (true, false, false) => NodeHealth::CurrentOnly,
            (false, true, true) => NodeHealth::Reconnected(self.fresh_ms),
            (false, false, false) => NodeHealth::Failed,
            // A successful test alone does not prove the active adapter switched.
            _ => NodeHealth::Unavailable,
        }
    }
}

fn runtime() -> PathBuf {
    let project = Path::new(env!("CARGO_MANIFEST_DIR"));
    let Some(exe) = std::env::current_exe().ok() else {
        return project.join("runtime");
    };
    let local = exe.with_file_name("runtime");
    if !local.is_dir() && (cfg!(test) || exe.starts_with(project.join("target"))) {
        return project.join("runtime");
    }
    local
}

fn verify(path: &Path, hash: &str) -> Result<File> {
    let mut file = crate::update::pin(path, false).context("无法锁定运行文件，请检查安装目录")?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0_u8; 128 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    ensure!(
        format!("{:x}", hasher.finalize()) == hash,
        "运行文件校验失败，请重新准备 Roxi 运行包"
    );
    Ok(file)
}

// Keep the exact verified files readable, but deny writes and replacement
// through launch, lazy Wintun loading, hot reloads and rule conversion.
struct VerifiedRuntime {
    exe: PathBuf,
    _application: File,
    _directory: File,
    _image: File,
    _wintun: Option<File>,
}

fn verified_exe(tun: bool) -> Result<VerifiedRuntime> {
    verified_exe_in(&runtime(), tun)
}

fn verified_exe_in(base: &Path, tun: bool) -> Result<VerifiedRuntime> {
    let application = crate::update::pin(base.parent().context("找不到应用目录")?, true)?;
    let directory = crate::update::pin(base, true)?;
    let exe = base.join("mihomo.exe");
    let image = verify(&exe, EXE_HASH).context("Roxi 专用 Mihomo 核心缺失或已损坏")?;
    let dll = base.join("wintun.dll");
    let wintun = if tun || crate::update::exists(&dll, false)? {
        Some(verify(&dll, DLL_HASH).context("Wintun 缺失或已损坏")?)
    } else {
        None
    };
    Ok(VerifiedRuntime {
        exe,
        _application: application,
        _directory: directory,
        _image: image,
        _wintun: wintun,
    })
}

#[derive(Clone, Copy)]
pub enum Listener {
    Configured,
    Temporary,
}

impl Listener {
    // Mihomo serves HTTP and SOCKS5 TCP/UDP on a single loopback port.
    fn pair_udp(self, mut mixed: TcpListener) -> Result<(TcpListener, UdpSocket)> {
        // Windows allocates ephemeral TCP ports independently of UDP. Only
        // temporary checks may change ports when another process owns UDP.
        let mut retries = match self {
            Self::Configured => 0,
            Self::Temporary => 4,
        };
        loop {
            let addr = mixed.local_addr()?;
            match UdpSocket::bind(addr) {
                Ok(udp) => return Ok((mixed, udp)),
                Err(e) if retries > 0 && e.kind() == std::io::ErrorKind::AddrInUse => {
                    retries -= 1;
                    mixed = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
                        .context("无法分配临时代理端口")?;
                }
                Err(e) => {
                    return Err(e).with_context(|| {
                        format!("本地代理端口 {} 的 UDP 已被占用或不可用", addr.port())
                    });
                }
            }
        }
    }
}

#[derive(Default)]
struct DirectIpStack(Option<bool>);

impl DirectIpStack {
    fn sync(&mut self, desired: bool, put: impl FnOnce() -> Option<StatusCode>) {
        if self.0 != Some(desired) {
            // A lost reply may have followed a successful PUT. Forget the
            // previous value too so the next network poll always retries.
            self.0 = (put() == Some(StatusCode::NO_CONTENT)).then_some(desired);
        }
    }
}

pub struct Core {
    process: Managed,
    runtime: VerifiedRuntime,
    dir: PathBuf,
    work: TempDir,
    port: u16,
    ctl: u16,
    secret: String,
    client: Client,
    config: Value,
    active_rules: Option<String>,
    direct_stack: DirectIpStack,
    tun: bool,
    stopped: bool,
}

fn candidate(
    settings: &Settings,
    dir: &Path,
    work: &Path,
    port: u16,
    ctl: u16,
    key: &str,
) -> Result<(Value, Option<String>)> {
    let (files, version) = (settings.policy == Policy::Rule)
        .then(|| rules::stage(dir, work))
        .transpose()?
        .unzip();
    Ok((config::build(settings, port, ctl, key, files)?, version))
}

impl Core {
    // Self-tests, soak tests and temporary cores must coexist with a running client.
    pub fn start(dir: &Path, settings: &Settings) -> Result<Self> {
        Self::start_cancellable(dir, settings, Listener::Temporary, &|| false)
    }

    pub fn start_cancellable(
        dir: &Path,
        settings: &Settings,
        listener: Listener,
        cancel: &dyn Fn() -> bool,
    ) -> Result<Self> {
        ensure!(!cancel(), "已取消连接");
        let requested = match listener {
            Listener::Configured => {
                ensure!(settings.proxy_port != 0, "本地代理端口应为 1–65535");
                settings.proxy_port
            }
            Listener::Temporary => 0,
        };
        let mixed = TcpListener::bind((Ipv4Addr::LOCALHOST, requested)).with_context(|| {
            if requested == 0 {
                "无法分配临时代理端口".to_owned()
            } else {
                format!("本地代理端口 {requested} 已被占用或不可用，请在设置中更换")
            }
        })?;
        let (mixed, udp) = listener.pair_udp(mixed)?;
        let port = mixed.local_addr()?.port();
        let controller = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).context("无法分配控制端口")?;
        let ctl = controller.local_addr()?.port();
        let tun = settings.capture == Capture::Tun;
        let runtime = verified_exe(tun)?;
        fs::create_dir_all(dir)?;
        let work = tempfile::Builder::new()
            .prefix("session-")
            .tempdir_in(dir)?;
        let secret = Uuid::new_v4().simple().to_string();
        let (config, active_rules) = candidate(settings, dir, work.path(), port, ctl, &secret)?;
        let client = Client::builder()
            .no_proxy()
            .redirect(RedirectPolicy::none())
            .connect_timeout(Duration::from_secs(1))
            .timeout(Duration::from_secs(3))
            .build()?;
        Managed::launch_checked(&runtime.exe, work.path(), &config, true, tun, cancel)?
            .wait_checked(cancel)?;
        // v1.19.36 constructs Hysteria 2's TLS verifier while parsing, before
        // ApplyConfig installs custom CAs. Prime the trust store first. This
        // also keeps TUN off until we verify the two local listeners.
        let bootstrap = json!({
            "mixed-port":port, "external-controller":config["external-controller"],
            "secret":secret, "bind-address":"127.0.0.1", "allow-lan":false,
            "log-level":"silent", "tls":config.get("tls").cloned().unwrap_or_else(||json!({})),
            "rules":["MATCH,REJECT"]
        });
        drop((mixed, udp, controller));
        let process =
            Managed::launch_checked(&runtime.exe, work.path(), &bootstrap, false, tun, cancel)?;
        let mut core = Self {
            process,
            runtime,
            dir: dir.to_owned(),
            work,
            port,
            ctl,
            secret,
            client,
            config,
            active_rules,
            direct_stack: DirectIpStack::default(),
            tun,
            stopped: false,
        };
        core.wait_ready(cancel)?;
        let (_, ipv4_only) = crate::platform::network_state();
        core.sync_direct_stack(ipv4_only);
        core.apply(&core.config)?;
        Ok(core)
    }

    fn request(&self, method: reqwest::Method, path: &str) -> RequestBuilder {
        self.client
            .request(method, format!("http://127.0.0.1:{}{path}", self.ctl))
            .bearer_auth(&self.secret)
    }

    pub fn sync_direct_stack(&mut self, ipv4_only: bool) -> Option<bool> {
        let request = self.request(reqwest::Method::PUT, "/proxies/DIRECT/ip-stack");
        self.direct_stack.sync(ipv4_only, || {
            request
                .query(&[("ipv4-only", ipv4_only)])
                .timeout(Duration::from_millis(750))
                .send()
                .ok()
                .map(|response| response.status())
        });
        self.direct_stack.0
    }

    fn get(&self, path: &str) -> Result<Value> {
        Ok(self
            .request(reqwest::Method::GET, path)
            .send()?
            .error_for_status()?
            .json()?)
    }

    fn wait_ready(&mut self, cancel: &dyn Fn() -> bool) -> Result<()> {
        let deadline = self.process.deadline();
        while Instant::now() < deadline {
            ensure!(!cancel(), "已取消连接");
            ensure!(self.alive(), "Mihomo 启动失败，请检查本地端口与配置");
            if self.process.owns_ports(self.port, self.ctl)? {
                let version = self.get("/version").context("核心身份验证失败")?;
                ensure!(version["version"] == "v1.19.36-roxi.7", "核心版本不匹配");
                return Ok(());
            }
            sleep(Duration::from_millis(75));
        }
        bail!("核心启动超时，未能确认本机端口归属")
    }

    fn check_applied(&self, config: &Value) -> Result<()> {
        let live = self.get("/configs")?;
        ensure!(
            live["mixed-port"] == self.port && live["allow-lan"] == false,
            "本机代理端口异常"
        );
        if self.tun {
            ensure!(
                live["tun"]["enable"] == true && live["tun"]["device"] == "Roxi",
                "TUN 设备未启用，请检查管理员权限和 VPN 冲突"
            );
        }
        if config["rule-providers"]["cn-ip"].is_object() {
            let loaded = self.get("/providers/rules")?;
            for provider in &rules::PROVIDERS {
                let category = provider.id;
                ensure!(
                    loaded["providers"][category]["ruleCount"]
                        .as_u64()
                        .unwrap_or_default()
                        > 0,
                    "核心未能载入有效的 {category} 规则"
                );
            }
        }
        Ok(())
    }

    pub fn active_rules(&self) -> Option<&str> {
        self.active_rules.as_deref()
    }

    pub fn port(&self) -> u16 {
        self.port
    }
    pub fn alive(&mut self) -> bool {
        !self.stopped && self.process.running()
    }

    pub fn check_node(&self) -> Result<()> {
        self.prepare_node_check()?()
    }

    pub fn preview_route(&self, host: &str) -> Result<String> {
        let reply: Value = self
            .request(reqwest::Method::POST, "/proxies/HY2/rule-preview")
            .timeout(Duration::from_secs(1))
            .json(&json!({"host":host}))
            .send()?
            .error_for_status()?
            .json()?;
        let policy = match reply["exit"].as_str() {
            Some("DIRECT") => "直连",
            Some("HY2") => "代理",
            _ => bail!("预演返回的出口无效"),
        };
        let hits = reply["matches"]
            .as_array()
            .context("预演结果无效")?
            .iter()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>();
        let reason = if reply["adaptive"] == true {
            "默认出口，符合条件时可自适应"
        } else {
            "优先命中第一项"
        };
        Ok(format!("{policy} · {reason}\n{}", hits.join("  →  ")))
    }

    pub fn prepare_node_check(&self) -> Result<impl FnOnce() -> Result<()> + Send + use<>> {
        ensure!(self.config["proxies"][0]["name"] == "HY2", "请先添加服务器");
        let request = self
            .request(reqwest::Method::POST, "/proxies/HY2/handshake")
            .timeout(Duration::from_secs(10));
        Ok(move || {
            let response = request
                .send()
                .map_err(|_| anyhow::anyhow!("无法读取节点状态，请确认核心仍在运行"))?;
            match response.status() {
                StatusCode::NO_CONTENT => Ok(()),
                StatusCode::GATEWAY_TIMEOUT => bail!("连接节点超时，请检查地址、端口和 UDP 网络"),
                StatusCode::SERVICE_UNAVAILABLE => bail!("无法连接节点，请检查网络、密码和证书"),
                _ => bail!("核心无法检查节点，请确认使用配套的 Roxi 核心"),
            }
        })
    }

    pub fn prepare_health_check(&self) -> Result<impl FnOnce() -> NodeHealth + Send + use<>> {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT_CHECK: AtomicU64 = AtomicU64::new(1);
        ensure!(self.config["proxies"][0]["name"] == "HY2", "请先添加服务器");
        // Assign before dispatch, so a late pre-wake thread cannot supersede
        // the check for the new network, even on the same controller.
        let request = self
            .request(reqwest::Method::POST, "/proxies/HY2/health")
            .header("X-Roxi-Check", NEXT_CHECK.fetch_add(1, Ordering::Relaxed))
            .timeout(Duration::from_secs(10));
        Ok(move || {
            request
                .send()
                .ok()
                .filter(|response| response.status() == StatusCode::OK)
                .and_then(|response| response.json::<HealthReply>().ok())
                .map(HealthReply::outcome)
                .unwrap_or_default()
        })
    }

    pub fn prepare_exit_test(&self) -> impl FnOnce() -> Result<u16, ExitTestError> + Send + use<> {
        self.exit_test_for(EXIT_TEST_URL)
    }

    // Explicit diagnostics use fixed targets only. Never submit a browsing
    // destination to a second resolver, and never fall back to DIRECT.
    pub fn prepare_diagnosis(
        &self,
        health: NodeHealth,
    ) -> impl FnOnce() -> crate::model::Connectivity + Send + use<> {
        let google = self.prepare_exit_test();
        let other = self.exit_test_for("https://cp.cloudflare.com/generate_204");
        let dns = self.tun.then(|| {
            [("A", 1), ("AAAA", 28)].map(|(kind, rr)| {
                (
                    self.request(reqwest::Method::GET, "/dns/query")
                        .timeout(Duration::from_secs(4))
                        .query(&[("name", "www.google.com"), ("type", kind)]),
                    rr,
                )
            })
        });
        move || {
            if !health.usable() {
                return crate::model::Connectivity {
                    health,
                    ..Default::default()
                };
            }
            let dns = dns.map(|pair| {
                pair.map(|(request, rr)| {
                    let reply: Value = request.send().ok()?.error_for_status().ok()?.json().ok()?;
                    if reply["Status"] != 0 {
                        return None;
                    }
                    Some(
                        reply["Answer"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter(|entry| entry["type"] == rr)
                            .count(),
                    )
                })
            });
            crate::model::Connectivity {
                health,
                dns,
                https: [google().ok(), other().ok()],
            }
        }
    }

    fn exit_test_for(
        &self,
        url: &str,
    ) -> impl FnOnce() -> Result<u16, ExitTestError> + Send + use<> {
        use ExitTestError::{Failed, Timeout};
        let url = url.to_owned();
        // Test the named outbound, bypassing local routing and the mixed
        // port. The probe must neither go DIRECT nor inflate user traffic.
        let delay = self
            .request(reqwest::Method::GET, "/proxies/HY2/delay")
            .query(&[
                ("url", url.as_str()),
                ("timeout", "5000"),
                ("expected", "204"),
            ])
            .timeout(Duration::from_secs(6));
        let state = self.request(reqwest::Method::GET, "/proxies/HY2");
        move || {
            let response = delay
                .send()
                .map_err(|e| if e.is_timeout() { Timeout } else { Failed })?;
            if response.status() == StatusCode::GATEWAY_TIMEOUT {
                return Err(Timeout);
            }
            let read = |response: reqwest::blocking::Response| {
                response.error_for_status()?.json::<Value>()
            };
            let data = read(response).map_err(|_| Failed)?;
            let ms = data["delay"]
                .as_u64()
                .and_then(|n| u16::try_from(n).ok())
                .filter(|ms| *ms > 0)
                .ok_or(Failed)?;
            // Mihomo v1.19.36 checks the expected status in its per-URL
            // history. The /delay response alone accepts any HTTP status.
            let proxy = state.send().and_then(read).map_err(|_| Failed)?;
            if proxy["extra"][&url]["alive"] != true {
                return Err(Failed);
            }
            Ok(ms)
        }
    }

    pub fn final_stats(&self) -> Result<Stats> {
        self.read_stats(Duration::from_millis(300))
    }

    pub fn stats(&self) -> Result<Stats> {
        self.read_stats(Duration::from_secs(3))
    }

    /// Invalidate exactly the currently published generation. A PUT already
    /// in flight may arrive later, but cannot revive an older generation.
    pub fn prepare_network_revoke(&self, generation: u64) -> impl FnOnce() + Send + use<> {
        let req = self
            .request(reqwest::Method::PUT, "/proxies/HY2/route-choices")
            .timeout(Duration::from_secs(1))
            .json(&json!({"generation":generation + 1,"choices":[]}));
        move || {
            // The controller independently confirms the empty publication
            // or stops the core on its next tick, including on a lost reply.
            let _ = req.send();
        }
    }

    // The monitor may have sealed this generation first. Repeating the same
    // drain returns the old generation's withdrawals without re-enabling it.
    pub fn revoke_choices(&self, generation: u64) -> Result<Vec<roxi_routing::Target>> {
        #[derive(serde::Deserialize)]
        struct Receipt {
            generation: u64,
            revoked: Vec<roxi_routing::Target>,
        }
        let receipt: Receipt = self
            .request(reqwest::Method::PUT, "/proxies/HY2/route-choices")
            .timeout(Duration::from_millis(750))
            .json(&json!({"generation":generation + 1,"choices":[],"drain":true}))
            .send()?
            .error_for_status()?
            .json()?;
        ensure!(receipt.generation == generation, "核心返回了过期的分流状态");
        Ok(receipt.revoked)
    }

    fn read_stats(&self, timeout: Duration) -> Result<Stats> {
        let json: Value = self
            .request(reqwest::Method::GET, "/connections?drain=true")
            .timeout(timeout)
            .send()?
            .error_for_status()?
            .json()?;
        // These counters are incremented by the core, even for connections
        // that never appear in an active-connection poll.
        let count = |key: &str| json[key].as_u64().context("核心缺少分流统计");
        let up = Split::new(
            count("uploadTotal")?,
            count("proxyUploadTotal")?,
            count("directUploadTotal")?,
        )?;
        let down = Split::new(
            count("downloadTotal")?,
            count("proxyDownloadTotal")?,
            count("directDownloadTotal")?,
        )?;
        let mut active: Vec<_> = json["connections"]
            .as_array()
            .into_iter()
            .flatten()
            .collect();
        active.sort_unstable_by_key(|v| std::cmp::Reverse(v["start"].as_str().unwrap_or_default()));
        let closed = json["closed"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(connection);
        let items = active
            .into_iter()
            .filter_map(connection)
            .chain(closed)
            .collect();
        Ok((up, down, items))
    }

    fn apply(&self, cfg: &Value) -> Result<()> {
        self.request(reqwest::Method::PUT, "/configs?force=false")
            .timeout(Duration::from_secs(12))
            .json(&json!({"payload":serde_json::to_string(cfg)?}))
            .send()?
            .error_for_status()?;
        self.check_applied(cfg)
    }

    fn replace(&self, cfg: &Value, trust_changed: bool) -> Result<()> {
        if trust_changed {
            // A change of issuer must never reuse the previous server's trust.
            let mut staging = cfg.clone();
            staging["proxies"] = json!([]);
            staging["rules"] = json!(["MATCH,REJECT"]);
            staging["rule-providers"] = json!({});
            if self.tun {
                staging["dns"]["nameserver"] = json!(["system://"]);
            }
            self.apply(&staging)?;
        }
        self.apply(cfg)
    }

    pub fn reload(&mut self, settings: &Settings) -> Result<()> {
        ensure!(
            self.tun == (settings.capture == Capture::Tun),
            "切换接管方式需要重启核心"
        );
        let (cfg, version) = candidate(
            settings,
            &self.dir,
            self.work.path(),
            self.port,
            self.ctl,
            &self.secret,
        )?;
        if cfg == self.config && self.alive() {
            ensure!(
                self.process.owns_ports(self.port, self.ctl)?,
                "控制端口已失效"
            );
            self.check_applied(&cfg)?;
            self.active_rules = version;
            return Ok(());
        }
        Managed::launch(&self.runtime.exe, self.work.path(), &cfg, true)?.expect_success()?;
        ensure!(
            self.process.owns_ports(self.port, self.ctl)?,
            "控制端口已失效"
        );
        let trust_changed = self.config["tls"] != cfg["tls"];
        if let Err(e) = self.replace(&cfg, trust_changed) {
            if self.replace(&self.config, trust_changed).is_err() {
                self.stop();
                bail!("新旧配置均无法应用，已停止核心，请恢复网络");
            }
            return Err(e).context("新配置应用失败，已恢复原配置");
        }
        self.config = cfg;
        self.active_rules = version;
        Ok(())
    }

    pub fn stop(&mut self) {
        if self.stopped {
            return;
        }
        if self.tun
            && self.process.running()
            && self
                .process
                .owns_ports(self.port, self.ctl)
                .unwrap_or(false)
        {
            // Let Mihomo release Wintun, interface DNS, routes and WFP filters
            // before terminating the process. The platform module checks residuals.
            let _ = self
                .request(reqwest::Method::PATCH, "/configs")
                .json(&json!({"tun":{"enable":false}}))
                .send();
        }
        self.process.terminate();
        self.stopped = true;
    }
}
impl Drop for Core {
    fn drop(&mut self) {
        self.stop()
    }
}

fn connection(item: &Value) -> Option<Connection> {
    let metadata = &item["metadata"];
    // The core exposes internal DNS trackers but excludes them from its totals.
    if metadata["type"]
        .as_str()
        .is_some_and(|t| t.eq_ignore_ascii_case("Inner"))
    {
        return None;
    }
    let exit = match item["chains"][0].as_str() {
        Some("HY2") => Some(Exit::Proxy),
        Some("DIRECT") => Some(Exit::Direct),
        _ => None,
    };
    let port = &metadata["destinationPort"];
    let host = metadata["host"].as_str().unwrap_or_default();
    let ip = metadata["destinationIP"].as_str().unwrap_or_default();
    let process = ["processPath", "process"]
        .into_iter()
        .filter_map(|k| metadata[k].as_str())
        .find(|v| !v.is_empty())
        .unwrap_or("未知");
    let chain = item["chains"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(|c| match c {
            "DIRECT" => "直连",
            "HY2" => "代理 · Hysteria 2",
            other => other,
        })
        .collect::<Vec<_>>()
        .join(" → ");
    let payload = item["rulePayload"].as_str().unwrap_or_default();
    let kind = item["rule"].as_str().unwrap_or_default();
    let rule = match (kind, payload) {
        ("RuleSet", "google") => "Google".to_owned(),
        ("RuleSet", "cn-domain") => "国内域名".to_owned(),
        ("RuleSet", "microsoft-cn") => "微软国内服务".to_owned(),
        ("RuleSet", "apple-cn") => "苹果国内服务".to_owned(),
        ("RuleSet", "gfw") => "GFWList".to_owned(),
        ("RuleSet", "openai") => "OpenAI".to_owned(),
        ("RuleSet", "github") => "GitHub".to_owned(),
        ("RuleSet", "cn-ip") => "国内 IP".to_owned(),
        ("DomainWildcard", p) => format!("域名通配符 {p}"),
        ("Match", "roxi-adaptive") => "自适应直连".to_owned(),
        ("Match", _) => "默认出口".to_owned(),
        ("", _) => "未知".to_owned(),
        (_, p) => format!("{kind} {p}"),
    };
    Some(Connection {
        id: item["id"].as_str()?.into(),
        matched_default: kind == "Match" && payload.is_empty(),
        port: port
            .as_u64()
            .and_then(|v| u16::try_from(v).ok())
            .or_else(|| port.as_str()?.parse().ok())
            .unwrap_or_default(),
        exit,
        uploaded: item["upload"].as_u64().unwrap_or_default(),
        downloaded: item["download"].as_u64().unwrap_or_default(),
        active: !item["durationMs"].is_number(),
        duration_ms: item["durationMs"].as_u64(),
        failure_count: 1,
        config_epoch: 0,
        dial_epoch: item["dialEpoch"].as_u64().unwrap_or_default(),
        failure: match item["failure"].as_str().unwrap_or_default() {
            "" => None,
            "timeout" => Some("连接超时"),
            "dns" => Some("DNS 解析失败"),
            "refused" => Some("连接被拒绝"),
            "reset" => Some("连接重置"),
            "unreachable" => Some("网络不可达"),
            "tls" => Some("TLS 握手失败"),
            "canceled" => Some("已取消"),
            _ => Some("连接失败"),
        },
        host: host.into(),
        ip: ip.into(),
        process: process.into(),
        network: metadata["network"]
            .as_str()
            .unwrap_or_default()
            .to_ascii_uppercase(),
        chain,
        rule,
    })
}
