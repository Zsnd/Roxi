use super::*;

const LEGACY_MAX_MS: i64 = 7 * 86_400_000;
const MAX_SAVED: usize = 64;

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
    pub(crate) fn migrate(&mut self, now: i64) -> bool {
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
