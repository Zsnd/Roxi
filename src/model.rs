use anyhow::{Context, Result, bail, ensure};
use ipnet::IpNet;
use serde::{Deserialize, Serialize};
use std::{cmp::Reverse, collections::HashSet, net::IpAddr};
use url::Url;

pub(crate) use roxi_routing::address::{LOCAL_NETS, LOCAL_SUFFIXES};
use roxi_routing::address::{ensure_nonlocal, hostname};

fn protected(net: &IpNet) -> bool {
    LOCAL_NETS
        .iter()
        .any(|s| s.parse::<IpNet>().is_ok_and(|lan| lan.contains(net)))
}

macro_rules! choices {
    ($name:ident, $first:ident => $label:literal, $($key:ident => $text:literal),+) => {
        #[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Hash, Serialize, Deserialize)]
        pub enum $name { #[default] $first, $($key),+ }
        impl $name {
            pub fn label(self) -> &'static str {
                match self { Self::$first => $label, $(Self::$key => $text),+ }
            }
        }
    };
}
choices!(Policy, Rule=>"按规则", Global=>"全局代理", Direct=>"全部直连");
choices!(Capture, System=>"系统代理", Tun=>"TUN");
choices!(Exit, Direct=>"直连", Proxy=>"代理");
choices!(RuleKind, Domain=>"精确域名", Wildcard=>"域名通配符", Suffix=>"域名后缀", Cidr=>"IP / 网段", ProcessPath=>"程序路径", ProcessName=>"进程名");

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Server {
    pub name: String,
    pub host: String,
    pub port: u16,
    pub password: String,
    pub sni: String,
    pub obfs: String,
    pub obfs_password: String,
    #[serde(default)]
    pub ca_pem: String,
    #[serde(default)]
    pub fingerprint: String,
    #[serde(default)]
    pub up: String,
    #[serde(default)]
    pub down: String,
}
impl Default for Server {
    fn default() -> Self {
        Self {
            name: String::new(),
            host: String::new(),
            port: 443,
            password: String::new(),
            sni: String::new(),
            obfs: String::new(),
            obfs_password: String::new(),
            ca_pem: String::new(),
            fingerprint: String::new(),
            up: String::new(),
            down: String::new(),
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rule {
    pub kind: RuleKind,
    pub value: String,
    pub exit: Exit,
    pub enabled: bool,
}
impl Default for Rule {
    fn default() -> Self {
        Self {
            kind: RuleKind::Domain,
            value: String::new(),
            exit: Exit::Direct,
            enabled: true,
        }
    }
}
pub const DEFAULT_PROXY_PORT: u16 = 5678;

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub server: Option<Server>,
    pub backups: Vec<Server>,
    pub auto_switch: bool,
    pub policy: Policy,
    pub adaptive: bool,
    pub capture: Capture,
    pub proxy_port: u16,
    pub rules: Vec<Rule>,
    pub autostart: bool,
    // Last successful start or explicit stop, independent of shutdown cleanup.
    pub was_running: bool,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            server: None,
            backups: Vec::new(),
            auto_switch: false,
            policy: Policy::Rule,
            adaptive: true,
            capture: Capture::System,
            proxy_port: DEFAULT_PROXY_PORT,
            rules: vec![],
            autostart: false,
            was_running: false,
        }
    }
}

#[derive(Clone, Default, Debug, PartialEq, Eq)]
pub struct Connection {
    pub id: String,
    pub matched_default: bool,
    pub host: String,
    pub ip: String,
    pub process: String,
    pub rule: String,
    pub chain: String,
    pub network: String,
    pub port: u16,
    pub exit: Option<Exit>,
    pub uploaded: u64,
    pub downloaded: u64,
    pub active: bool,
    pub duration_ms: Option<u64>,
    pub failure: Option<&'static str>,
    pub failure_count: u32,
    pub config_epoch: u64,
    pub dial_epoch: u64,
}

pub fn adaptive_candidate(policy: Policy, c: &Connection) -> Option<roxi_routing::Target> {
    if policy != Policy::Rule
        || !c.matched_default
        || !c.active
        || c.exit != Some(Exit::Proxy)
        || c.network != "TCP"
        || c.port == 0
        || c.process.is_empty()
        || c.process == "未知"
    {
        return None;
    }
    let host = if c.host.is_empty() { &c.ip } else { &c.host };
    roxi_routing::endpoint(host, c.port, &c.process)
}

#[derive(Clone, PartialEq, Eq)]
pub struct Confirmation {
    pub accept: &'static str,
    pub note: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UpdateIssue {
    Download,
    Load,
}

#[derive(Clone, Default, Debug, PartialEq, Eq)]
pub enum AppUpdate {
    #[default]
    Idle,
    Checking,
    Current,
    Available(String),
    Preparing,
    Failed,
}

impl AppUpdate {
    pub fn busy(&self) -> bool {
        matches!(self, Self::Checking | Self::Preparing)
    }
}

#[derive(Clone, Default)]
pub struct Snapshot {
    pub diagnosing: bool,
    pub connectivity: Option<Connectivity>,
    pub timeline: std::collections::VecDeque<(std::time::Instant, &'static str)>,
    pub route_preview: Option<(String, String)>,
    pub ipv4_only: Option<bool>,
    pub app_update: AppUpdate,
    pub last_error: Option<crate::maintenance::Issue>,
    pub last_repair: Option<bool>,
    pub repair_only: bool,
    pub settings: Settings,
    pub connected: bool,
    pub busy: bool,
    pub connecting: bool,
    pub cancelling: bool,
    pub node_health: Option<NodeHealth>,
    pub message: String,
    pub error: bool,
    pub confirmation: Option<Confirmation>,
    pub admin: bool,
    pub recovery: bool,
    pub rules_version: String,
    pub active_rules: Option<String>,
    pub rules_save_id: u64,
    pub restored_id: u64,
    pub traffic: crate::traffic::Traffic,
    pub cumulative: crate::traffic::Traffic,
    pub monthly: crate::traffic::Monthly,
    pub traffic_read_only: bool,
    pub node_ping: String,
    pub exit_delay: String,
    pub testing: bool,
    pub recent: Vec<Connection>,
    pub adaptive_active: bool,
    pub assessments: Vec<roxi_routing::View>,
    pub updating: bool,
    pub update_status: String,
    pub update_issue: Option<UpdateIssue>,
    pub update_feedback: Option<(std::time::Instant, &'static str)>,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum NodeHealth {
    #[default]
    Unavailable,
    Failed,
    CurrentOnly,
    Healthy(u64),
    Reconnected(u64),
}

impl NodeHealth {
    pub fn usable(self) -> bool {
        matches!(
            self,
            Self::CurrentOnly | Self::Healthy(_) | Self::Reconnected(_)
        )
    }

    pub fn summary(self) -> String {
        match self {
            Self::Unavailable => "无法读取 HY2 检测结果，请检查代理核心。".into(),
            Self::Failed => "HY2 当前连接和新建连接均失败，请检查 UDP 网络、节点或证书。".into(),
            Self::CurrentOnly => "HY2 当前连接可用，新建连接失败，已保留当前连接。".into(),
            Self::Healthy(ms) => format!("HY2 当前连接可用 · 新建连接认证通过 {ms} ms"),
            Self::Reconnected(ms) => {
                format!("HY2 原连接失效 · 新建连接认证通过 {ms} ms，已自动重连")
            }
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Connectivity {
    pub health: NodeHealth,
    pub dns: Option<[Option<usize>; 2]>,
    pub https: [Option<u16>; 2],
}

impl Connectivity {
    pub fn summary(&self) -> String {
        let health = self.health.summary();
        if !self.health.usable() {
            return format!("{health}未继续测试出口。");
        }
        let count = |n: Option<usize>| n.map_or_else(|| "查询失败".into(), |n| format!("{n} 条"));
        let dns = self.dns.map_or_else(
            || "系统代理模式未接管 DNS".into(),
            |[a, aaaa]| format!("内核 DNS · A {} · AAAA {}", count(a), count(aaaa)),
        );
        let label = |ms: Option<u16>| ms.map_or_else(|| "未通过".into(), |n| format!("{n} ms"));
        format!(
            "{health}\n{dns}\n出口 HTTPS · Google {} · Cloudflare {}",
            label(self.https[0]),
            label(self.https[1])
        )
    }
}

impl Snapshot {
    pub fn node_unhealthy(&self) -> bool {
        self.node_health.is_some_and(|health| !health.usable())
    }

    pub fn record(&mut self, event: &'static str) {
        if self
            .timeline
            .back()
            .is_some_and(|(_, label)| *label == event)
        {
            return;
        }
        if self.timeline.len() == 32 {
            self.timeline.pop_front();
        }
        self.timeline.push_back((std::time::Instant::now(), event));
    }

    pub fn should_resume(&self, login: bool) -> bool {
        (!login || self.settings.autostart)
            && self.settings.was_running
            && self.settings.server.is_some()
            && !self.repair_only
    }

    // A reconnect or a rule edit can also load a previously pending revision.
    pub fn sync_active_rules(&mut self, version: Option<&str>) {
        self.active_rules = version.map(str::to_owned);
        if self.update_issue == Some(UpdateIssue::Load) && !self.pending_rules() {
            self.update_issue = None;
            self.update_status.clear();
        }
    }

    pub fn pending_rules(&self) -> bool {
        self.active_rules
            .as_ref()
            .is_some_and(|loaded| *loaded != self.rules_version)
    }
}

#[derive(Clone)]
pub enum Action {
    Connect,
    Resume { login: bool },
    Disconnect,
    Confirm,
    Cancel,
    Save(Settings),
    SaveAndConnect(Settings),
    MeasureLatency,
    PreviewRoute(String),
    Diagnose,
    Clear,
    Update,
    CheckApp,
    UpdateApp(String),
    Restore(Box<Settings>),
    Repair,
    Elevate,
    Quit,
}

impl Server {
    fn normalized(&self) -> Result<Self> {
        let mut s = self.clone();
        for v in [
            &s.host,
            &s.name,
            &s.password,
            &s.sni,
            &s.obfs,
            &s.obfs_password,
        ] {
            ensure!(
                v.len() <= 4096 && !v.chars().any(char::is_control),
                "服务器参数过长或包含控制字符"
            );
        }
        s.name = s.name.trim().to_owned();
        ensure!(s.name.chars().count() <= 80, "名称最多 80 个字符");
        let h = s.host.trim();
        let bare = h
            .strip_prefix('[')
            .and_then(|s| s.strip_suffix(']'))
            .unwrap_or(h);
        s.host = if let Ok(ip) = bare.parse::<IpAddr>() {
            ip.to_string()
        } else {
            hostname(h).context("服务器地址格式有误，请填域名或 IP")?
        };
        ensure!(s.port != 0, "端口范围是 1–65535");
        ensure!(!s.password.is_empty(), "请填写服务器密码");
        s.sni = if s.sni.trim().is_empty() {
            String::new()
        } else {
            hostname(&s.sni).context("SNI 应为证书域名")?
        };
        let fingerprint = s.fingerprint.trim().replace(':', "").to_ascii_lowercase();
        ensure!(
            s.fingerprint.trim().is_empty()
                || (fingerprint.len() == 64 && fingerprint.bytes().all(|b| b.is_ascii_hexdigit())),
            "证书指纹应为 64 位十六进制 SHA-256 值"
        );
        s.fingerprint = fingerprint;
        match s.obfs.as_str() {
            "" => ensure!(s.obfs_password.is_empty(), "请启用混淆或清除混淆密码"),
            "salamander" => ensure!(!s.obfs_password.is_empty(), "请填写混淆密码"),
            _ => bail!("仅支持 Salamander 混淆"),
        }
        for rate in [&mut s.up, &mut s.down] {
            let value = rate.trim();
            if value.is_empty() {
                rate.clear();
                continue;
            }
            let (numeric, unit) = value.split_at(
                value
                    .find(|c: char| !c.is_ascii_digit())
                    .unwrap_or(value.len()),
            );
            // Mihomo interprets B as bytes and b as bits. Only the prefix
            // and the trailing "ps" can be normalized without changing rate.
            let unit = unit.trim();
            let bytes = unit.as_bytes().iter().rev().nth(2) == Some(&b'B');
            let unit = match unit.to_ascii_lowercase().as_str() {
                "bps" => {
                    if bytes {
                        "Bps"
                    } else {
                        "bps"
                    }
                }
                "kbps" => {
                    if bytes {
                        "KBps"
                    } else {
                        "Kbps"
                    }
                }
                "mbps" | "" => {
                    if bytes {
                        "MBps"
                    } else {
                        "Mbps"
                    }
                }
                "gbps" => {
                    if bytes {
                        "GBps"
                    } else {
                        "Gbps"
                    }
                }
                _ => bail!("请用 Mbps、Kbps 或 Gbps 填写带宽"),
            };
            ensure!(
                numeric.parse::<u32>().is_ok_and(|n| n > 0),
                "无效的上行或下行带宽"
            );
            *rate = format!("{numeric} {unit}");
        }
        s.validate_ca()?;
        Ok(s)
    }
    fn validate_ca(&self) -> Result<()> {
        use rustls::pki_types::{CertificateDer, pem::PemObject};
        if self.ca_pem.is_empty() {
            return Ok(());
        }
        const BAD: &str = "无法解析 CA 证书，请重新导入有效的 PEM 证书";
        let mut remaining = self.ca_pem.trim();
        ensure!(self.ca_pem.len() <= 131072 && !remaining.is_empty(), BAD);
        let mut roots = rustls::RootCertStore::empty();
        const END: &str = "-----END CERTIFICATE-----";
        while !remaining.is_empty() {
            ensure!(remaining.starts_with("-----BEGIN CERTIFICATE-----"), BAD);
            let end = remaining.find(END).context(BAD)? + END.len();
            let cert = CertificateDer::from_pem_slice(&remaining.as_bytes()[..end]).context(BAD)?;
            roots.add(cert).context(BAD)?;
            remaining = remaining[end..].trim_start();
        }
        Ok(())
    }
    pub fn validate(&self) -> Result<()> {
        self.normalized().map(drop)
    }
}

fn decode(v: &str) -> Result<String> {
    Ok(percent_encoding::percent_decode_str(v)
        .decode_utf8()
        .context("链接包含无效编码")?
        .into_owned())
}

pub fn parse_link(text: &str) -> Result<Server> {
    let raw = text.trim();
    ensure!(
        raw.len() <= 16384 && !raw.chars().any(char::is_control),
        "请粘贴单条分享链接"
    );
    for (pos, _) in raw.match_indices('%') {
        ensure!(
            raw.as_bytes()
                .get(pos + 1..pos + 3)
                .is_some_and(|pair| pair.iter().all(u8::is_ascii_hexdigit)),
            "链接包含不完整的百分号编码"
        );
    }
    let u = Url::parse(raw)
        .map_err(|_| anyhow::anyhow!("无法识别链接，请检查地址和端口。暂不支持端口跳跃"))?;
    ensure!(
        matches!(u.scheme(), "hy2" | "hysteria2") && matches!(u.path(), "" | "/"),
        "只接受 hy2 或 hysteria2 单节点链接"
    );
    let mut password = decode(u.username())?;
    if let Some(p) = u.password() {
        password.push(':');
        password.push_str(&decode(p)?);
    }
    let mut s = Server {
        name: decode(u.fragment().unwrap_or_default())?,
        host: decode(u.host_str().context("链接缺少服务器地址")?)?,
        port: u.port().unwrap_or(443),
        password,
        ..Default::default()
    };
    let mut seen = HashSet::new();
    let mut insecure = false;
    for (key, value) in u.query_pairs() {
        ensure!(seen.insert(key.to_string()), "链接中存在重复参数");
        ensure!(!value.contains('\u{fffd}'), "链接参数不是有效 UTF-8");
        match key.as_ref() {
            "sni" => s.sni = value.into_owned(),
            "obfs" => s.obfs = value.into_owned(),
            "obfs-password" => s.obfs_password = value.into_owned(),
            "insecure" if matches!(value.as_ref(), "0" | "false") => {}
            "insecure" if matches!(value.as_ref(), "1" | "true") => insecure = true,
            "pinSHA256" => s.fingerprint = value.into_owned(),
            _ => bail!("链接包含尚不支持的参数，未改变当前配置"),
        }
    }
    ensure!(
        !insecure || !s.fingerprint.trim().is_empty(),
        "请使用包含可信证书指纹的链接，不能直接跳过证书验证"
    );
    s.normalized()
}

// Keep wildcards separate from hostname() so server addresses, SNI and
// one-click rules from connection metadata always require a literal host.
fn wildcard_name(input: &str) -> Result<String> {
    let raw = input.strip_suffix('.').unwrap_or(input);
    ensure!(raw.contains(['*', '?']), "请填写带 * 或 ? 的域名");
    let mut labels = Vec::new();
    for label in raw.split('.') {
        let mut part = if label.is_ascii() {
            label.to_ascii_lowercase()
        } else {
            // IDNA maps a whole label, so wildcard labels require ASCII.
            ensure!(
                !label.contains(['*', '?']),
                "含通配符的域名段请用英文或数字"
            );
            hostname(label)?
        };
        ensure!(
            !part.is_empty()
                && part.len() <= 63
                && !part.starts_with('-')
                && !part.ends_with('-')
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'*' | b'?')),
            "域名通配符格式有误，例如 *.example.com 或 cdn?.example.com"
        );
        // Adjacent stars have identical semantics; normalize duplicate rules.
        let mut star = false;
        part.retain(|ch| {
            let repeated = star && ch == '*';
            star = ch == '*';
            !repeated
        });
        labels.push(part);
    }
    let pattern = labels.join(".");
    ensure!(
        pattern.len() <= 253 && pattern.bytes().any(|b| b.is_ascii_alphabetic()),
        "请填写有效的域名通配符"
    );
    Ok(pattern)
}

impl Rule {
    fn targets_client(&self) -> bool {
        let value = self.value.trim();
        let name = match self.kind {
            RuleKind::ProcessName => value,
            RuleKind::ProcessPath => value
                .trim_matches('"')
                .rsplit(['/', '\\'])
                .next()
                .unwrap_or_default(),
            _ => return false,
        };
        ["Roxi.exe", "routex.exe", "mihomo.exe"]
            .iter()
            .any(|n| name.eq_ignore_ascii_case(n))
    }

    #[cfg(test)]
    pub fn validate(&self) -> Result<()> {
        self.normalized().map(drop)
    }
    pub fn normalized(&self) -> Result<Self> {
        let v = self.value.trim();
        ensure!(
            !self.enabled || !self.targets_client(),
            "不能修改代理程序自身的出口"
        );
        ensure!(
            !v.is_empty()
                && v.len() <= 1024
                && !v.contains(',')
                && !v.chars().any(char::is_control),
            "请填入规则目标，不能包含逗号或换行"
        );
        let value = match self.kind {
            RuleKind::Domain | RuleKind::Suffix | RuleKind::Wildcard => {
                let host = match self.kind {
                    RuleKind::Wildcard => wildcard_name(v)?,
                    RuleKind::Suffix => hostname(
                        v.strip_prefix("*.")
                            .or_else(|| v.strip_prefix('.'))
                            .unwrap_or(v),
                    )?,
                    _ => hostname(v)?,
                };
                ensure_nonlocal(&host)?;
                host
            }
            RuleKind::Cidr => {
                let net = if let Ok(ip) = v.parse::<IpAddr>() {
                    IpNet::from(ip)
                } else {
                    v.parse::<IpNet>()
                        .context("请填入有效的 IP 或 CIDR 网段")?
                        .trunc()
                };
                ensure!(!self.enabled || !protected(&net), "本机与保留网段始终直连");
                net.to_string()
            }
            RuleKind::ProcessName => {
                ensure!(
                    !v.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|']),
                    "进程名只能包含文件名，例如 app.exe"
                );
                v.to_string()
            }
            RuleKind::ProcessPath => {
                let path = v.trim_matches('"').replace('/', "\\");
                ensure!(
                    std::path::Path::new(&path).is_absolute()
                        && !path.contains(['*', '?', '<', '>', '|', '"'])
                        && !path.ends_with('\\'),
                    "请填入程序的完整路径"
                );
                path
            }
        };
        Ok(Self {
            value,
            ..self.clone()
        })
    }
    pub(crate) fn priority(&self) -> (u8, Reverse<usize>) {
        match self.kind {
            RuleKind::Domain => (0, Reverse(0)),
            RuleKind::Wildcard => (
                1,
                Reverse(
                    self.value
                        .bytes()
                        .filter(|b| !matches!(b, b'*' | b'?'))
                        .count(),
                ),
            ),
            RuleKind::Suffix => (2, Reverse(self.value.len())),
            RuleKind::Cidr => (
                3,
                Reverse(
                    self.value
                        .parse::<IpNet>()
                        .map_or(0, |x| x.prefix_len() as usize),
                ),
            ),
            RuleKind::ProcessPath => (4, Reverse(0)),
            RuleKind::ProcessName => (5, Reverse(0)),
        }
    }
}

pub fn ordered_rules(rules: &[Rule]) -> Vec<Rule> {
    let mut active: Vec<_> = rules.iter().filter(|r| r.enabled).cloned().collect();
    active.sort_by_key(Rule::priority);
    active
}

impl Settings {
    pub const MAX_SERVERS: usize = 32;

    pub fn select_backup(&mut self, index: usize) -> Result<()> {
        let current = self.server.as_mut().context("请先保存服务器")?;
        let backup = self.backups.get_mut(index).context("备用服务器已变更")?;
        std::mem::swap(current, backup);
        Ok(())
    }

    pub fn selects_backup_from(&self, previous: &Self) -> bool {
        self.server
            .as_ref()
            .is_some_and(|v| previous.backups.contains(v))
            && previous
                .server
                .as_ref()
                .is_some_and(|v| self.backups.contains(v))
    }

    // Older versions accepted rules shadowed by the built-in protection.
    // Preserve them for editing, but don't let an inert rule block startup.
    pub(crate) fn normalize_saved(mut self) -> Result<Self> {
        for r in &mut self.rules {
            if r.targets_client()
                || (r.kind == RuleKind::Cidr
                    && r.value.parse::<IpNet>().is_ok_and(|net| protected(&net)))
            {
                r.enabled = false;
            }
        }
        // Do not drop a broken legacy CA and implicitly downgrade trust.
        // Keep it editable, but reject activation and disable auto-resume.
        if let Some(s) = self.server.as_mut()
            && s.validate_ca().is_err()
        {
            let ca = std::mem::take(&mut s.ca_pem);
            let mut profile = self.normalized()?;
            if let Some(node) = &mut profile.server {
                node.ca_pem = ca;
            }
            profile.was_running = false;
            return Ok(profile);
        }
        self.normalized()
    }
    pub fn validate(&self) -> Result<()> {
        self.normalized().map(drop)
    }
    pub fn normalized(&self) -> Result<Self> {
        ensure!(self.proxy_port != 0, "本地代理端口应为 1–65535");
        ensure!(
            self.server.is_some() || self.backups.is_empty(),
            "请先选择当前服务器"
        );
        ensure!(
            self.backups.len() < Self::MAX_SERVERS,
            "最多保存 32 台服务器"
        );
        let mut normalized = self.clone();
        normalized.server = self.server.as_ref().map(Server::normalized).transpose()?;
        normalized.auto_switch &= !normalized.backups.is_empty();
        for node in &mut normalized.backups {
            *node = node.normalized()?;
        }
        if !normalized.backups.is_empty() {
            let mut nodes = Vec::new();
            for node in normalized.server.iter().chain(&normalized.backups) {
                let mut key = node.clone();
                key.name.clear();
                ensure!(!nodes.contains(&key), "已有相同的服务器配置");
                nodes.push(key);
            }
        }
        let mut seen = HashSet::new();
        for r in &mut normalized.rules {
            *r = r.normalized()?;
            ensure!(
                seen.insert((r.kind, r.value.to_lowercase())),
                "规则已存在，请编辑原有条目"
            );
        }
        Ok(normalized)
    }
}
#[cfg(test)]
mod tests;
