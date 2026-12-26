//! A TLS measurement can start a trial; it never promotes an exit.
//! Learning uses only comparable transfers to the same destination and app.
use crate::model::{Connection, Exit, Policy, Rule};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::net::{IpAddr, SocketAddr};
mod memory;
pub use memory::Memory;
use memory::{Backoffs, Cause, Remembered};

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Target {
    pub host: String,
    pub process: String,
}

pub fn candidate(policy: Policy, c: &Connection) -> Option<Target> {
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
    endpoint(host, c.port, &c.process)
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
            crate::model::LOCAL_NETS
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

fn endpoint(host: &str, port: u16, process: &str) -> Option<Target> {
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
    let host = Rule {
        value: host.to_owned(),
        ..Rule::default()
    }
    .normalized()
    .ok()?
    .value;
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

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Ok,
    Timeout,
    Reset,
    Changed,
    Passive,
    Unknown,
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Outcome {
    pub status: Status,
    #[serde(default)]
    pub elapsed_ms: u32,
}

#[derive(Clone, Copy, Debug, Deserialize)]
pub struct Pair {
    pub generation: u64,
    pub direct: Outcome,
    pub hy2: Outcome,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Hint {
    #[default]
    Hold,
    Direct,
    Proxy,
    Unreliable,
}

fn median(mut values: Vec<u64>) -> u64 {
    if values.is_empty() {
        return 0;
    }
    values.sort_unstable();
    values[(values.len() - 1) / 2].midpoint(values[values.len() / 2])
}

fn stable(pairs: &[Pair]) -> bool {
    pairs.len() == 5
        && pairs
            .iter()
            .all(|p| p.direct.status == Status::Ok && p.hy2.status == Status::Ok)
}

pub fn hint(pairs: &[Pair]) -> Hint {
    if !stable(pairs) {
        return if pairs.len() == 5
            && pairs
                .iter()
                .all(|p| p.hy2.status == Status::Ok && p.direct.status != Status::Unknown)
            && pairs
                .iter()
                .filter(|p| p.direct.status != Status::Ok)
                .count()
                >= 2
        {
            Hint::Unreliable
        } else {
            Hint::Hold
        };
    }
    let d = median(pairs.iter().map(|p| p.direct.elapsed_ms as u64).collect());
    let p = median(pairs.iter().map(|p| p.hy2.elapsed_ms as u64).collect());
    if faster_ms(d, p) {
        Hint::Direct
    } else if faster_ms(p, d) {
        Hint::Proxy
    } else {
        Hint::Hold
    }
}

fn faster_ms(d: u64, p: u64) -> bool {
    d.saturating_add(50) <= p && 5 * d as u128 <= 4 * p as u128
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Delivery {
    pub trial_id: u64,
    pub id: String,
    pub host: String,
    pub process: String,
    pub exit: String,
    pub family: String,
    pub start_ms: i64,
    pub end_ms: i64,
    pub t4_ms: u64,
    pub t64_ms: u64,
    pub t512_ms: u64,
    pub bps: u64,
    pub bytes: u64,
    pub stalled: bool,
}

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub enum Advice {
    #[default]
    Hold,
    Direct,
    Proxy,
}

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    Page,
    #[default]
    Small,
    Body,
    Download,
}

#[derive(Clone, Default, Debug)]
pub struct Comparison {
    pub stage: Stage,
    pub direct_n: usize,
    pub proxy_n: usize,
    pub direct: u64,
    pub proxy: u64,
    pub family: String,
    pub advice: Advice,
}

struct Window {
    end: i64,
    start: i64,
    n: usize,
    bytes: u64,
    value: u64,
    compare: bool,
    stage: Stage,
    family: String,
    direct: bool,
}

// A group of overlapping flows can supply at most one observation. In
// particular an eight-way download is never eight successful trials.
pub fn assess(samples: &[Delivery]) -> Comparison {
    // Keep the small-page, body and sustained-transfer histories separate.
    // Prefer paired downloads when both exits have supplied them. A one-sided
    // download cannot erase the only comparison available for a web page.
    let mut streams: [Vec<&Delivery>; 3] = Default::default();
    let mut seen = HashSet::new();
    for s in samples {
        if (s.t4_ms > 0 || s.t64_ms > 0 || s.t512_ms > 0 || s.bps > 0 || s.stalled)
            && s.end_ms > s.start_ms
            && !s.id.is_empty()
            && seen.insert(&s.id)
            && matches!(s.exit.as_str(), "HY2" | "DIRECT")
        {
            let class = if s.bps > 0 {
                0
            } else if s.t64_ms > 0 || s.t512_ms > 0 {
                1
            } else {
                2
            };
            streams[class].push(s)
        }
    }
    let mut fallback = Comparison::default();
    for group in streams {
        if group.is_empty() {
            continue;
        }
        let result = compare_group(group);
        if result.direct_n > 0 && result.proxy_n > 0 {
            return result;
        }
        // Prefer a usable proxy baseline to a direct-only display sample.
        if fallback.proxy_n == 0 && (result.proxy_n > 0 || fallback.direct_n == 0) {
            fallback = result;
        }
    }
    fallback
}

fn compare_group(mut ordered: Vec<&Delivery>) -> Comparison {
    ordered.sort_by_key(|s| s.start_ms);
    let mut windows: Vec<Window> = Vec::new();
    for s in ordered {
        let direct = s.exit == "DIRECT";
        let (stage, value) = if s.bps > 0 {
            (Stage::Download, s.bps)
        } else if s.t512_ms > 0 {
            (Stage::Body, s.t512_ms)
        } else if s.t64_ms > 0 {
            (Stage::Small, s.t64_ms)
        } else {
            (Stage::Page, s.t4_ms)
        };
        if let Some(w) = windows
            .iter_mut()
            .rev()
            .find(|w| w.direct == direct && w.end > s.start_ms)
        {
            w.compare &=
                stage == Stage::Download && w.stage == stage && !s.stalled && s.family == w.family;
            w.bytes = w.bytes.saturating_add(s.bytes);
            w.end = w.end.max(s.end_ms);
            w.n += 1;
            w.value = w.bytes.saturating_mul(1000) / w.end.saturating_sub(w.start) as u64;
        } else {
            windows.push(Window {
                start: s.start_ms,
                end: s.end_ms,
                n: 1,
                bytes: s.bytes,
                value,
                stage,
                direct,
                family: s.family.clone(),
                compare: !s.stalled && value > 0,
            })
        }
    }
    windows.sort_by_key(|w| std::cmp::Reverse(w.end));
    let Some(base) = windows
        .iter()
        .find(|w| !w.direct && w.compare)
        .or_else(|| windows.iter().find(|w| w.compare))
    else {
        return Comparison::default();
    };
    let mut result = Comparison {
        stage: base.stage,
        family: base.family.clone(),
        ..Default::default()
    };
    let records = |direct: bool| {
        windows
            .iter()
            .filter(|w| w.direct == direct)
            .take(3)
            .collect::<Vec<_>>()
    };
    let mut sides = [vec![], vec![]];
    let mut compatible = true;
    for (i, side) in sides.iter_mut().enumerate() {
        for w in records(i == 0) {
            if w.compare && w.stage == base.stage && w.family == base.family {
                side.push(w.value);
                compatible &= w.n == base.n;
            } else {
                compatible = false
            }
        }
    }
    let [d, p] = sides;
    result.direct_n = d.len();
    result.proxy_n = p.len();
    result.direct = median(d.clone());
    result.proxy = median(p.clone());
    if !compatible || d.len() < 2 || p.is_empty() {
        return result;
    }
    // For sparse sites a single proxy baseline can be enough, but only if
    // both real direct transfers beat it decisively, including the worst one.
    if d.len() < 3 || p.len() < 3 {
        let decisive = |left: &[u64], right: &[u64]| {
            let worst = if base.stage == Stage::Download {
                *left.iter().min().unwrap()
            } else {
                *left.iter().max().unwrap()
            };
            let best = if base.stage == Stage::Download {
                *right.iter().max().unwrap()
            } else {
                *right.iter().min().unwrap()
            };
            if base.stage == Stage::Download {
                worst >= best.saturating_mul(2)
            } else {
                worst.saturating_mul(2) <= best && worst.saturating_add(100) <= best
            }
        };
        if decisive(&d, &p) {
            result.advice = Advice::Direct
        } else if decisive(&p, &d) {
            result.advice = Advice::Proxy
        }
        return result;
    }
    let wins = |left: &[u64], right: &[u64], a: u64, b: u64| {
        if base.stage == Stage::Download {
            left.iter().min() > right.iter().max() && 4 * a as u128 >= 5 * b as u128
        } else {
            left.iter().max() < right.iter().min() && faster_ms(a, b)
        }
    };
    result.advice = if wins(&d, &p, result.direct, result.proxy) {
        Advice::Direct
    } else if wins(&p, &d, result.proxy, result.direct) {
        Advice::Proxy
    } else {
        Advice::Hold
    };
    result
}

use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

const HISTORY: Duration = Duration::from_secs(1800);
const PROBE_INTERVAL: Duration = Duration::from_secs(30);
const MAX_TARGETS: usize = 128;

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    #[default]
    Observe,
    Trial,
    Direct,
}

#[derive(Clone, Debug, Serialize)]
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

#[derive(Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct State {
    #[serde(default)]
    slow_bps: u64,
    #[serde(default)]
    check_bps: u64,
    #[serde(default)]
    slow_ms: u64,
    #[serde(default)]
    check_ms: u64,
    #[serde(default)]
    reason: String,
    #[serde(default)]
    slot: u64,
    #[serde(default)]
    trial_id: u64,
    #[serde(default)]
    active_data: bool,
    #[serde(default)]
    connection_id: String,
    #[serde(default)]
    pin: String,
    #[serde(default)]
    family: String,
    host: String,
    process: String,
    mode: Mode,
    remaining: usize,
    failed: bool,
}

impl State {
    fn checking(&self) -> bool {
        self.mode == Mode::Direct
            && ((self.slow_bps > 0 && self.check_bps == 0)
                || (self.slow_ms > 0 && self.check_ms == 0))
    }

    fn proxy_won_recheck(&self) -> bool {
        // Go arms a bounded comparison after an absolute or relative drop.
        // Only paired metrics count. A slowdown alone never changes an exit.
        if self.slow_ms > 0 && self.slow_bps == 0 && self.check_bps == 0 {
            return self.check_ms > 0
                && self.check_ms <= self.slow_ms / 2
                && self.slow_ms - self.check_ms >= 100;
        }
        self.slow_ms == 0
            && self.check_ms == 0
            && self.slow_bps > 0
            && self.slow_bps <= self.check_bps / 2
            && self.check_bps - self.slow_bps >= 128 * 1024
    }
}
#[derive(Default, Clone, Deserialize)]
pub struct Report {
    pub generation: u64,
    #[serde(default)]
    revoked: Vec<Target>,
    samples: Vec<Delivery>,
    states: Vec<State>,
}
pub struct Job {
    pub target: Target,
    pub id: String,
    pub generation: u64,
    slot: u64,
    issue: u64,
}
#[derive(Clone, Debug)]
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

struct Entry {
    rechecking: bool,
    target: Target,
    slot: u64,
    connection_id: String,
    last_id: String,
    mode: Mode,
    issue: u64,
    trial_start: u64,
    family: String,
    remaining: usize,
    cooldown: Option<Instant>,
    pairs: VecDeque<(Instant, Pair)>,
    comparison: Comparison,
    first_seen: Instant,
    last: Option<Instant>,
    invalid: Option<Instant>,
    passive: bool,
}
impl Entry {
    fn new(target: Target, slot: u64, first_seen: Instant) -> Self {
        Self {
            rechecking: false,
            target,
            slot,
            connection_id: String::new(),
            last_id: String::new(),
            mode: Mode::Observe,
            issue: 0,
            trial_start: 0,
            family: "unknown".into(),
            remaining: 0,
            cooldown: None,
            pairs: VecDeque::new(),
            comparison: Default::default(),
            first_seen,
            last: None,
            invalid: None,
            passive: false,
        }
    }
    fn ready(&self, now: Instant) -> bool {
        self.passive
            || self.pairs.back().is_some_and(|(at, p)| {
                now.saturating_duration_since(*at) < HISTORY
                    && p.direct.status == Status::Ok
                    && p.hy2.status == Status::Ok
            })
    }
    fn view(&self, now: Instant) -> View {
        let pairs = self
            .pairs
            .iter()
            .filter(|(at, _)| now.saturating_duration_since(*at) < HISTORY)
            .map(|(_, p)| *p)
            .collect::<Vec<_>>();
        let d: Vec<u64> = pairs
            .iter()
            .filter(|p| p.direct.status == Status::Ok)
            .map(|p| p.direct.elapsed_ms as u64)
            .collect();
        let p: Vec<u64> = pairs
            .iter()
            .filter(|p| p.hy2.status == Status::Ok)
            .map(|p| p.hy2.elapsed_ms as u64)
            .collect();
        let cooling = self.cooldown.is_some_and(|t| now < t);
        let c = &self.comparison;
        let advice = if self.mode != Mode::Trial
            && ((!cooling && self.ready(now)) || (cooling && c.advice == Advice::Proxy))
        {
            c.advice
        } else {
            Advice::Hold
        };
        View {
            rechecking: self.rechecking,
            target: self.target.clone(),
            mode: self.mode,
            remaining: self.remaining,
            tested: pairs.len(),
            direct_ok: d.len(),
            proxy_ok: p.len(),
            direct_ms: median(d),
            proxy_ms: median(p),
            hint: hint(&pairs),
            comparison: c.clone(),
            advice,
            cooling,
        }
    }
    fn activate(&mut self, mode: Mode) {
        self.mode = mode;
        self.family = self.comparison.family.clone();
        self.issue += 1;
        if mode == Mode::Trial {
            self.trial_start = self.issue;
            self.comparison.direct_n = 0;
            self.comparison.direct = 0;
            self.comparison.advice = Advice::Hold;
        }
        self.remaining = if mode == Mode::Trial { 3 } else { 0 };
    }
    fn retire(&mut self, now: Instant, backoffs: &mut Backoffs, cause: Cause) {
        self.mode = Mode::Observe;
        self.passive = false;
        self.remaining = 0;
        self.trial_start = 0;
        self.rechecking = false;
        // Backoff can now be shorter than the sample horizon. An expired
        // timer cannot grant another trial from the old pin or TLS evidence.
        self.pairs.clear();
        self.cooldown = Some(backoffs.record(&self.target, now, cause));
    }
    fn advance(
        &mut self,
        st: &State,
        now: Instant,
        blocked: bool,
        backoffs: &mut Backoffs,
    ) -> bool {
        self.rechecking = st.checking();
        self.remaining = st.remaining;
        let ready = !blocked && self.ready(now);
        let c = &self.comparison;
        let family_changed = c.proxy_n > 0 && self.family != c.family;
        match self.mode {
            Mode::Observe => {
                if st.mode == Mode::Observe
                    && ready
                    && (c.proxy_n >= 1
                        || (st.active_data && !st.pin.is_empty())
                        || (!st.pin.is_empty()
                            && !self.passive
                            && self.pairs.back().is_some_and(|(_, p)| {
                                faster_ms(p.direct.elapsed_ms.into(), p.hy2.elapsed_ms.into())
                            })))
                    && (c.proxy_n == 0 || st.family.is_empty() || st.family == c.family)
                    && self.cooldown.is_none_or(|t| now >= t)
                {
                    self.activate(Mode::Trial);
                    if !st.family.is_empty() {
                        self.family.clone_from(&st.family);
                    }
                    return true;
                }
            }
            Mode::Trial => {
                if !st.failed && ready && !family_changed && c.advice == Advice::Direct {
                    self.activate(Mode::Direct);
                    backoffs.clear(&self.target);
                    return true;
                }
            }
            // A pause in probing unrelated sites cannot revoke a working
            // direct path. The core still validates the address every time.
            Mode::Direct => {}
        }
        if self.mode == Mode::Observe {
            return false;
        }
        let cause = if st.failed {
            Cause::failure(&st.reason)
        } else if family_changed {
            Cause::Address
        } else if c.advice == Advice::Proxy || (self.mode == Mode::Direct && st.proxy_won_recheck())
        {
            Cause::ProxyFaster
        } else if (self.mode == Mode::Trial && (!ready || st.mode == Mode::Observe))
            || (self.mode == Mode::Direct && st.mode != Mode::Direct)
        {
            Cause::Inconclusive
        } else {
            return false;
        };
        self.retire(now, backoffs, cause);
        true
    }
}

#[derive(Default)]
pub struct Lab {
    pub generation: u64,
    active: bool,
    entries: Vec<Entry>,
    blocked_until: Option<Instant>,
    next_probe: Option<Instant>,
    saved: Remembered,
    backoffs: Backoffs,
}

impl Lab {
    pub fn active(&self) -> bool {
        self.active
    }
    pub fn begin(&mut self) {
        self.reset();
        self.active = true;
    }
    pub fn reset(&mut self) {
        *self = Self {
            generation: self.generation + 1,
            ..Default::default()
        };
    }
    pub fn views(&self, now: Instant) -> Vec<View> {
        self.entries.iter().map(|e| e.view(now)).collect()
    }
    pub fn choices(&self) -> Vec<Choice> {
        // The core owns discovery. Never publish stale copies of the
        // observation set or implicitly refresh a trial's finite budget.
        self.entries
            .iter()
            .filter(|e| e.issue > 0)
            .map(|e| Choice {
                target: e.target.clone(),
                slot: e.slot,
                mode: e.mode,
                trial_id: e.issue,
                family: e.family.clone(),
                ttl_secs: match e.mode {
                    Mode::Trial => 600,
                    Mode::Direct | Mode::Observe => 0,
                },
            })
            .collect()
    }
    pub fn schedule(&mut self, now: Instant) -> Option<Job> {
        if !self.active
            || self.next_probe.is_some_and(|t| now < t)
            || self.blocked_until.is_some_and(|t| now < t)
        {
            return None;
        }
        let e = self
            .entries
            .iter_mut()
            .filter(|e| {
                e.mode == Mode::Observe
                    && !e.passive
                    && e.pairs.len() < 5
                    && !e.connection_id.is_empty()
                    && e.connection_id != e.last_id
                    && e.cooldown.is_none_or(|t| now >= t)
                    && e.last
                        .is_none_or(|t| now.saturating_duration_since(t) >= PROBE_INTERVAL)
            })
            // Age both queues together. New arrivals cannot continually
            // jump ahead of a returning host; ties prefer a first probe.
            .min_by_key(|e| (e.last.unwrap_or(e.first_seen), e.last.is_some()))?;
        e.last_id.clone_from(&e.connection_id);
        e.last = Some(now);
        self.next_probe = Some(now + Duration::from_secs(1));
        Some(Job {
            target: e.target.clone(),
            slot: e.slot,
            issue: e.issue,
            id: e.connection_id.clone(),
            generation: self.generation,
        })
    }
    pub fn finish(&mut self, job: &Job, pair: Pair, now: Instant) {
        if job.generation != self.generation || pair.generation != job.generation {
            return;
        }
        let Some(e) = self.entries.iter_mut().find(|e| {
            e.slot == job.slot
                && e.target == job.target
                && e.issue == job.issue
                && e.mode == Mode::Observe
                && e.last_id == job.id
        }) else {
            return;
        };
        if pair.direct.status == Status::Passive && pair.hy2.status == Status::Passive {
            e.passive = true;
            e.invalid = None;
            return;
        }
        // A healthy CDN can change addresses between two handshakes. Only
        // this destination's old evidence is invalid, not the network.
        if pair.direct.status == Status::Changed || pair.hy2.status == Status::Changed {
            e.pairs.clear();
            e.invalid = None;
            e.comparison = Comparison::default();
            return;
        }
        if pair.direct.status == Status::Unknown
            || pair.hy2.status == Status::Unknown
            || (pair.direct.status != Status::Ok && pair.hy2.status != Status::Ok)
        {
            e.invalid = Some(now);
            e.pairs.clear();
            let mut failed = HashSet::new();
            for row in &self.entries {
                if row
                    .invalid
                    .is_some_and(|t| now.saturating_duration_since(t) < Duration::from_secs(60))
                {
                    failed.insert(&row.target.host);
                }
            }
            if failed.len() >= 3 {
                self.blocked_until = Some(now + Duration::from_secs(120));
                for row in &mut self.entries {
                    row.pairs.clear();
                }
            }
            return;
        }
        e.invalid = None;
        e.pairs.push_back((now, pair));
        while e.pairs.len() > 5 {
            e.pairs.pop_front();
        }
    }
    // The core creates a slot at the final rule match, including for a
    // connection which opens and closes between controller polls. Reusing
    // the same name after eviction must not revive evidence from its old slot.
    pub fn observe(&mut self, r: Report, now: Instant, unix_ms: i64) -> bool {
        if !self.active || r.generation != self.generation {
            return false;
        }
        let blocked = self.blocked_until.is_some_and(|t| now < t);
        self.saved.observed();
        for target in &r.revoked {
            // Withdrawals can be replayed and can outlive the failed slot.
            // Use the saved row as a one-shot receipt, preferring an active
            // slot's explicit reason over a generic address revalidation.
            if self.saved.find(target).is_some()
                && !r
                    .states
                    .iter()
                    .any(|s| s.failed && s.host == target.host && s.process == target.process)
            {
                self.backoffs.record(target, now, Cause::Address);
            }
            self.saved.remove(target);
        }
        let mut changed = false;
        let mut previous: std::collections::HashMap<_, _> =
            self.entries.drain(..).map(|e| (e.slot, e)).collect();
        for st in r.states.into_iter().take(MAX_TARGETS) {
            if st.slot == 0 {
                continue;
            }
            let mut e = match previous.remove(&st.slot) {
                Some(e) if e.target.host == st.host && e.target.process == st.process => e,
                _ => {
                    let Some(target) = valid_target(&st.host, &st.process) else {
                        continue;
                    };
                    let mut e = Entry::new(target, st.slot, now);
                    e.cooldown = self.backoffs.deadline(&e.target, now);
                    e.issue = st.trial_id;
                    if let Some(m) = self.saved.find(&e.target) {
                        if st.mode == Mode::Direct && st.pin == m.pin && st.family == m.family {
                            e.mode = Mode::Direct;
                            e.family.clone_from(&m.family);
                            e.issue = st.trial_id.max(1);
                            e.trial_start = e.issue;
                        } else {
                            self.saved.remove(&e.target);
                        }
                    }
                    // A withdrawal may have raced the first report for a
                    // restored slot. Never accept a grant that wasn't saved.
                    if st.failed || (st.mode == Mode::Direct && e.mode != Mode::Direct) {
                        e.retire(now, &mut self.backoffs, Cause::failure(&st.reason));
                        changed |= st.mode == Mode::Direct;
                    }
                    e
                }
            };
            e.pairs
                .retain(|(at, _)| now.saturating_duration_since(*at) < HISTORY);
            let samples = r
                .samples
                .iter()
                .filter(|s| {
                    s.host == st.host
                        && s.process == st.process
                        && (s.exit == "HY2"
                            || (e.trial_start > 0
                                && (e.trial_start..=e.issue).contains(&s.trial_id)))
                        && s.end_ms <= unix_ms
                        && unix_ms.saturating_sub(s.end_ms) < HISTORY.as_millis() as i64
                })
                .cloned()
                .collect::<Vec<_>>();
            e.comparison = assess(&samples);
            let old = e.mode;
            changed |= e.advance(&st, now, blocked, &mut self.backoffs);
            if old == Mode::Trial && e.mode == Mode::Direct {
                self.saved.save(
                    Memory {
                        host: e.target.host.clone(),
                        process: e.target.process.clone(),
                        pin: st.pin.clone(),
                        family: e.family.clone(),
                        expires_ms: 0,
                    },
                    unix_ms,
                );
            } else if old == Mode::Direct && e.mode != Mode::Direct {
                self.saved.remove(&e.target);
            }
            e.connection_id = st.connection_id;
            self.entries.push(e);
        }
        changed
    }
}
#[cfg(test)]
mod tests;
