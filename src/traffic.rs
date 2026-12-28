//! Byte counters belong to the core. Polling the active connection list is
//! useful for the inspector only; flows can close between any two polls.
use crate::model::Connection;
use anyhow::{Context, Result};
use std::{collections::HashSet, time::Duration};

const RECENT_LIMIT: usize = 80;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Split {
    pub total: u64,
    pub proxy: u64,
    pub direct: u64,
    pub other: u64,
}

impl Split {
    pub fn new(total: u64, proxy: u64, direct: u64) -> Result<Self> {
        let other = total
            .checked_sub(proxy)
            .and_then(|n| n.checked_sub(direct))
            .context("核心流量合计与分项不一致")?;
        Ok(Self {
            total,
            proxy,
            direct,
            other,
        })
    }

    fn decreased(self, last: Self) -> bool {
        self.proxy < last.proxy || self.direct < last.direct || self.other < last.other
    }

    fn delta(self, last: Self) -> Self {
        Self {
            total: self.total - last.total,
            proxy: self.proxy - last.proxy,
            direct: self.direct - last.direct,
            other: self.other - last.other,
        }
    }

    fn plus(self, delta: Self) -> Result<Self> {
        // Both splits have balanced parts, so checking their sum covers each part.
        Ok(Self {
            total: self
                .total
                .checked_add(delta.total)
                .context("累计流量超出范围")?,
            proxy: self.proxy + delta.proxy,
            direct: self.direct + delta.direct,
            other: self.other + delta.other,
        })
    }

    fn rate(self, last: Self, elapsed: Duration) -> Self {
        if elapsed.is_zero() {
            return Self::default();
        }
        let rate = |bytes| (bytes as f64 / elapsed.as_secs_f64()) as u64;
        // Compute successive boundaries so rounding does not manufacture a
        // third category or lose a byte per second from the displayed sum.
        let total = rate(self.total - last.total);
        let proxy = rate(self.proxy - last.proxy);
        let known = rate((self.proxy - last.proxy) + (self.direct - last.direct));
        Self {
            total,
            proxy,
            direct: known - proxy,
            other: total - known,
        }
    }
}

pub type Stats = (Split, Split, Vec<Connection>);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Traffic {
    pub up: Split,
    pub down: Split,
    pub up_speed: Split,
    pub down_speed: Split,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Monthly {
    pub key: u32,
    pub counts: Traffic,
}

impl Monthly {
    pub fn roll(&mut self, key: u32) -> bool {
        if self.key == key {
            return false;
        }
        self.key = key;
        self.counts = Traffic::default();
        true
    }
}

pub fn calendar_month() -> u32 {
    let mut now = windows_sys::Win32::Foundation::SYSTEMTIME::default();
    // SAFETY: GetLocalTime initializes the entire, writable SYSTEMTIME.
    unsafe { windows_sys::Win32::System::SystemInformation::GetLocalTime(&mut now) };
    u32::from(now.wYear) * 100 + u32::from(now.wMonth)
}

impl Traffic {
    pub fn accumulate(&mut self, (up, down): (Split, Split)) -> Result<()> {
        (self.up, self.down) = (self.up.plus(up)?, self.down.plus(down)?);
        Ok(())
    }

    pub fn stop_rates(&mut self) {
        self.up_speed = Split::default();
        self.down_speed = Split::default();
    }
}

#[derive(Default)]
pub struct Tracker {
    up: Split,
    down: Split,
    reset: bool,
    config_epoch: u64,
}

impl Tracker {
    pub fn configuration_changed(&mut self) {
        self.config_epoch = self.config_epoch.wrapping_add(1);
    }

    /// Return only bytes since the last successful sample, even if the
    /// display has not refreshed. A core reset restarts both directions.
    pub fn observe(
        &mut self,
        up: Split,
        down: Split,
        items: Vec<Connection>,
        recent: &mut Vec<Connection>,
    ) -> (Split, Split) {
        let delta = if up.decreased(self.up) || down.decreased(self.down) {
            self.reset = true;
            recent.clear();
            (up, down)
        } else {
            (up.delta(self.up), down.delta(self.down))
        };
        self.up = up;
        self.down = down;
        // Active rows form a prefix. Closing the last ones needs neither a
        // new rows vector nor a hash table for the historical entries.
        if items.is_empty() {
            recent.truncate(RECENT_LIMIT);
            for row in recent.iter_mut().take_while(|row| row.active) {
                row.active = false;
            }
            return delta;
        }
        // A connection can close between the active snapshot and history
        // drain. Its completed record contains the final counters and time.
        let ended: HashSet<_> = items
            .iter()
            .filter(|item| item.duration_ms.is_some() || item.failure.is_some())
            .map(|item| item.id.clone())
            .collect();
        let mut current = HashSet::with_capacity(items.len());
        let mut rows = Vec::with_capacity(items.len() + RECENT_LIMIT);
        let mut closed = Vec::new();
        for mut item in items {
            item.config_epoch = self.config_epoch;
            item.active = item.duration_ms.is_none() && item.failure.is_none();
            if item.active && ended.contains(&item.id) {
                continue;
            }
            if current.insert(item.id.clone()) {
                if item.active {
                    rows.push(item);
                } else {
                    closed.push(item);
                }
            }
        }
        let limit = rows.len() + RECENT_LIMIT;
        for mut item in closed
            .into_iter()
            .chain(recent.drain(..).filter(|item| !current.contains(&item.id)))
        {
            item.active = false;
            if let Some(last) = rows.last_mut()
                && !last.active
                && item.failure.is_some()
                && item.failure == last.failure
                && item.config_epoch == last.config_epoch
                && item.dial_epoch == last.dial_epoch
                && item.host == last.host
                && item.ip == last.ip
                && item.port == last.port
                && item.process == last.process
                && item.network == last.network
                && item.rule == last.rule
                && item.chain == last.chain
                && item.exit == last.exit
            {
                last.failure_count = last
                    .failure_count
                    .max(1)
                    .saturating_add(item.failure_count.max(1));
            } else if rows.len() < limit {
                rows.push(item);
            } else {
                break;
            }
        }
        *recent = rows;
        delta
    }

    pub fn report(&mut self, t: &mut Traffic, elapsed: Duration) {
        if std::mem::take(&mut self.reset) {
            t.stop_rates();
        } else {
            t.up_speed = self.up.rate(t.up, elapsed);
            t.down_speed = self.down.rate(t.down, elapsed);
        }
        t.up = self.up;
        t.down = self.down;
    }
}

#[cfg(test)]
mod tests;
