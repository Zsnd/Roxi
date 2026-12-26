//! Android owns the VPN lifecycle, authenticated core transport and encrypted
//! storage. This library keeps the desktop decision engine and its constraints.
// --all-targets overrides lib.test=false. Only the integration test binary
// should exercise this library. The shared unit suite uses desktop storage.
#![cfg(not(test))]

use serde::Deserialize;
use serde_json::{Value, json};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

include!(concat!(env!("OUT_DIR"), "/shared.rs"));
use adaptive::{Job, Lab, Memory, Pair, Report, Target};

// The desktop-only Snapshot in model.rs is never constructed on Android.
// Satisfy its unused field types without linking Windows services.
mod maintenance {
    pub type Issue = ();
}
mod traffic {
    pub type Monthly = ();
    pub type Traffic = ();
}

mod native;

#[derive(Default)]
pub struct Bridge {
    scope: String,
    lab: Lab,
    pending: Option<Job>,
    checkpoint: Vec<Memory>,
}

#[derive(Deserialize)]
struct Saved {
    scope: String,
    format: u32,
    rows: Vec<Memory>,
}

#[derive(Deserialize)]
struct Receipt {
    generation: u64,
    revoked: Vec<Target>,
}

fn wall_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

fn error(reason: &str) -> String {
    json!({"error":reason}).to_string()
}

impl Bridge {
    fn response(&self, now: Instant, publish: bool) -> Value {
        let views: Vec<_> = self.lab.views(now).into_iter().map(|v| json!({
            "host":v.target.host, "process":v.target.process, "mode":v.mode,
            "tested":v.tested, "remaining":v.remaining, "directMs":v.direct_ms, "proxyMs":v.proxy_ms,
            "directOk":v.direct_ok, "proxyOk":v.proxy_ok, "cooling":v.cooling, "rechecking":v.rechecking
        })).collect();
        let mut out = json!({"scope":self.scope,"generation":self.lab.generation,"views":views});
        if publish {
            out["publish"] = json!({
                "generation":self.lab.generation,"automatic":true,
                "choices":self.lab.choices(),"remembered":self.lab.seeds()
            });
        }
        out
    }

    fn memory(&self, rows: &[Memory]) -> Value {
        if rows.is_empty() {
            return Value::String(String::new());
        }
        Value::String(json!({"scope": self.scope,"format":1,"rows":rows}).to_string())
    }

    pub fn begin(&mut self, scope: &str, remembered: &str) -> String {
        if self.lab.active() || scope.trim().is_empty() || scope.len() > 512 {
            return error("分流会话无效");
        }
        self.scope = scope.to_owned();
        self.lab.begin();
        let rows = if remembered.len() <= 256 * 1024 {
            serde_json::from_str::<Saved>(remembered)
                .ok()
                .filter(|s| s.scope == scope && s.format == 1)
                .map(|s| s.rows)
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        self.lab.restore(rows, wall_ms());
        self.checkpoint = self.lab.memories().to_vec();
        self.response(Instant::now(), true).to_string()
    }

    pub fn tick(&mut self, observations: &str, result: &str) -> String {
        if !self.lab.active() {
            return error("分流会话已结束");
        }
        let Ok(report) = serde_json::from_str::<Report>(observations) else {
            return error("分流记录无效");
        };
        if report.generation != self.lab.generation {
            return error("分流记录已过期");
        }
        let now = Instant::now();
        // Only one asynchronous probe may be outstanding. An empty string
        // means still pending, {} is a completed transport failure.
        if let Some(job) = &self.pending
            && !result.is_empty()
        {
            match serde_json::from_str::<Pair>(result) {
                Ok(pair) if pair.generation != job.generation => {}
                Ok(pair) => {
                    self.lab.finish(job, pair, now);
                    self.pending = None;
                }
                Err(_) => self.pending = None,
            }
        }
        let changed = self.lab.observe(report, now, wall_ms());
        let mut out = self.response(now, changed);
        if self.checkpoint != self.lab.memories() {
            self.checkpoint = self.lab.memories().to_vec();
            out["memory"] = self.memory(&self.checkpoint);
        }
        if self.pending.is_none()
            && let Some(job) = self.lab.schedule(now)
        {
            out["probe"] =
                json!({"generation":job.generation,"connectionId":job.id,"host":job.target.host});
            self.pending = Some(job);
        }
        out.to_string()
    }

    pub fn close(&mut self, rejected: &str) -> String {
        if !self.lab.active() {
            return error("分流会话已结束");
        }
        // An unacknowledged drain can hide withdrawals between the last
        // poll and shutdown. Do not replay those permissions next launch.
        match serde_json::from_str::<Receipt>(rejected) {
            Ok(r) if r.generation == self.lab.generation => {
                self.checkpoint.retain(|m| {
                    !r.revoked
                        .iter()
                        .any(|t| t.host == m.host && t.process == m.process)
                });
            }
            _ => self.checkpoint.clear(),
        }
        let out = json!({
            "generation": self.lab.generation, "scope":self.scope,
            "views": [], "memory":self.memory(&self.checkpoint)
        });
        self.lab.reset();
        self.pending = None;
        self.scope.clear();
        self.checkpoint.clear();
        out.to_string()
    }
}
