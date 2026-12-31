use super::*;

const LEGACY_MAX_MS: i64 = 7 * 86_400_000;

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
    pub fn valid(&self) -> bool {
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
    #[cfg(any(test, feature = "reference"))]
    pub(super) fn matches(&self, t: &Target) -> bool {
        self.host == t.host && self.process == t.process
    }
}
