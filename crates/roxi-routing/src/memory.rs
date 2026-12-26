use super::*;

const LEGACY_MAX_MS: i64 = 7 * 86_400_000;
const MAX_SAVED: usize = 64;

// This is a bounded, network-session-local negative cache. In contrast with
// direct seeds these records never grant access and never go to the core.
// They survive discovery slot eviction, but not a node/network change.
const MAX_BACKOFFS: usize = 4 * MAX_TARGETS;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Cause {
    Inconclusive,
    Address,
    Dns,
    Dial,
    ProxyFaster,
}

impl Cause {
    pub(super) fn failure(reason: &str) -> Self {
        match reason {
            "address" => Self::Address,
            "dns" => Self::Dns,
            _ => Self::Dial,
        }
    }

    fn delay(self, strikes: u8) -> Duration {
        let (base, cap) = match self {
            Self::Inconclusive | Self::Address => (30, 300),
            Self::Dns => (60, 300),
            Self::Dial => (300, 14_400),
            Self::ProxyFaster => (3600, 14_400),
        };
        Duration::from_secs((base << strikes.min(6)).min(cap))
    }
}

struct Backoff {
    target: Target,
    cause: Cause,
    strikes: u8,
    until: Instant,
}

#[derive(Default)]
pub(super) struct Backoffs(VecDeque<Backoff>);

impl Backoffs {
    pub(super) fn deadline(&self, target: &Target, now: Instant) -> Option<Instant> {
        self.0
            .iter()
            .find(|b| &b.target == target && b.until > now)
            .map(|b| b.until)
    }

    pub(super) fn clear(&mut self, target: &Target) {
        self.0.retain(|b| &b.target != target);
    }

    pub(super) fn record(&mut self, target: &Target, now: Instant, cause: Cause) -> Instant {
        let mut strikes = 0;
        if let Some(index) = self.0.iter().position(|b| &b.target == target) {
            let previous = &self.0[index];
            // A failure can outlive a slot. Never extend its cooldown just
            // because another copy of the same withdrawal has arrived.
            if previous.until > now {
                return previous.until;
            }
            if previous.cause == cause && now.duration_since(previous.until) < HISTORY {
                strikes = previous.strikes.saturating_add(1);
            }
            self.0.remove(index);
        }
        if self.0.len() >= MAX_BACKOFFS {
            // Prefer expiring stale history over an active proxy preference.
            if let Some((index, _)) = self.0.iter().enumerate().min_by_key(|(_, b)| b.until) {
                self.0.remove(index);
            }
        }
        let until = now + cause.delay(strikes);
        self.0.push_back(Backoff {
            target: target.clone(),
            cause,
            strikes,
            until,
        });
        until
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Memory {
    pub host: String,
    pub process: String,
    pub family: String,
    pub pin: String,
    // Zero is a validated choice with no deadline. Positive values exist
    // only in the original v0.5.3 DPAPI file.
    pub expires_ms: i64,
}

impl Memory {
    /// Upgrade a legacy expiry in place. Discard the record if this returns false.
    pub fn migrate(&mut self, now: i64) -> bool {
        if self.expires_ms != 0 {
            if self.expires_ms <= now || self.expires_ms > now.saturating_add(LEGACY_MAX_MS) {
                return false;
            }
            self.expires_ms = 0;
        }
        true
    }
    fn valid(&self) -> bool {
        if self.process.len() > 1024
            || valid_target(&self.host, &self.process).is_none_or(|t| t.host != self.host)
        {
            return false;
        }
        let Ok(pin) = self.pin.parse::<IpAddr>() else {
            return false;
        };
        if !public_ip(pin) || pin.to_canonical().to_string() != self.pin {
            return false;
        }
        let family = if pin.is_ipv4() { "v4" } else { "v6" };
        let literal = self
            .host
            .parse::<IpAddr>()
            .ok()
            .or_else(|| self.host.parse::<SocketAddr>().ok().map(|a| a.ip()));
        if let Some(actual) = literal {
            pin == actual && self.family == family
        } else {
            self.family == "unknown" || self.family == family
        }
    }
    pub(super) fn matches(&self, t: &Target) -> bool {
        self.host == t.host && self.process == t.process
    }
}

#[derive(Default)]
pub(super) struct Remembered {
    rows: Vec<Memory>,
    initial: bool,
}

impl Remembered {
    pub(super) fn observed(&mut self) {
        self.initial = false;
    }
    pub(super) fn find(&self, t: &Target) -> Option<&Memory> {
        self.rows.iter().find(|m| m.matches(t))
    }
    pub(super) fn remove(&mut self, t: &Target) {
        self.rows.retain(|m| !m.matches(t));
    }
    pub(super) fn save(&mut self, mut m: Memory, now: i64) {
        if !m.migrate(now) || !m.valid() {
            return;
        }
        self.rows
            .retain(|old| old.host != m.host || old.process != m.process);
        self.rows.insert(0, m);
        self.rows.truncate(MAX_SAVED);
    }
}

impl Lab {
    pub fn restore(&mut self, rows: Vec<Memory>, unix_ms: i64) {
        if !self.active || !self.entries.is_empty() {
            return;
        }
        self.saved = Remembered::default();
        // Both formats store newest first. Preserve this order on restart.
        for m in rows.into_iter().rev() {
            self.saved.save(m, unix_ms);
        }
        self.saved.initial = true;
    }
    pub fn memories(&self) -> &[Memory] {
        &self.saved.rows
    }
    // A persisted preference is sent only once. It cannot create a slot or
    // authorize a probe. A fresh final MATCH must still occur in the core.
    pub fn seeds(&self) -> &[Memory] {
        if self.saved.initial {
            &self.saved.rows
        } else {
            &[]
        }
    }
}
