use crate::{
    model::{Server, Settings},
    platform,
    traffic::{Monthly, Split, Traffic},
};
use anyhow::{Context, Result, ensure};
use roxi_routing::{Memory, Target};
use sha2::{Digest, Sha256};
use std::{collections::HashSet, fs, io, path::Path};
mod recovery;
pub use recovery::restore_damaged;

const FILE: &str = "settings.dpapi";
const MAX_SETTINGS_BYTES: usize = 4 * 1024 * 1024;
const TRAFFIC_FILE: &str = "traffic-v1.dpapi";
const ROUTES_FILE: &str = "adaptive-v1.dpapi";
const PENDING_ROUTES: &str = "adaptive-pending-v1.dpapi";

pub fn forget_routes(dir: &Path) -> Result<()> {
    remove_routes(&dir.join(ROUTES_FILE))?;
    remove_routes(&dir.join(PENDING_ROUTES))
}

fn remove_routes(path: &Path) -> Result<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e).context("无法清除自适应分流记录"),
    }
}

const MAX_ROUTE_BYTES: usize = 4 * 1024 * 1024;
const MAX_ROUTE_SCOPES: usize = 8;
const MAX_SCOPE_ENTRIES: usize = 64;

#[derive(serde::Serialize, serde::Deserialize)]
struct Scope {
    key: [u8; 32],
    routes: Vec<Memory>,
}

#[derive(Default, serde::Serialize, serde::Deserialize)]
struct RouteSnapshot<T> {
    revision: u64,
    scopes: T,
}

fn route_key(row: &Memory) -> [u8; 32] {
    Sha256::new()
        .chain_update(row.host.as_bytes())
        .chain_update([0])
        .chain_update(row.process.as_bytes())
        .finalize()
        .into()
}

#[derive(PartialEq)]
enum SnapshotState {
    // The most recent controller-acknowledged routes waiting for a readable base.
    Unread(Vec<Memory>),
    Main,
    Pending,
}

/// The key is fixed at activation. Never reassign old observations to a new
/// uplink or node, even when a network change races a controller poll.
pub struct RouteCache {
    key: [u8; 32],
    scopes: Vec<Scope>,
    state: SnapshotState,
    revision: u64,
    // Only while the initial read is blocked. A later empty checkpoint must
    // not undo an earlier replacement that was itself withdrawn during a lock.
    touched: HashSet<[u8; 32]>,
    // Routes recovered after activation were never seeded into this lab.
    // Their absence from subsequent reports is not a revocation.
    dormant: Vec<Memory>,
    dirty: bool,
}

impl RouteCache {
    fn read(path: &Path) -> Result<Option<RouteSnapshot<Vec<Scope>>>> {
        use windows_sys::Win32::Foundation::{ERROR_INVALID_DATA, ERROR_INVALID_PARAMETER};
        match fs::metadata(path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
            Ok(meta) => ensure!(meta.len() <= MAX_ROUTE_BYTES as u64, "分流记录过大"),
        }
        let bytes = fs::read(path)?;
        // Invalid encrypted or JSON data can be learned again. A sharing
        // violation or a temporarily unavailable user profile must be retried.
        let data = match platform::unprotect(&bytes) {
            Ok(data) => data,
            Err(e)
                if e.downcast_ref::<io::Error>()
                    .and_then(io::Error::raw_os_error)
                    .is_some_and(|code| {
                        matches!(code as u32, ERROR_INVALID_DATA | ERROR_INVALID_PARAMETER)
                    }) =>
            {
                return Ok(None);
            }
            Err(e) => return Err(e),
        };
        // 0.5.3 and 0.5.4 stored the scopes as an array without a revision.
        Ok(serde_json::from_slice(&data).ok().or_else(|| {
            serde_json::from_slice(&data)
                .ok()
                .map(|scopes| RouteSnapshot {
                    revision: 0,
                    scopes,
                })
        }))
    }

    pub fn open(dir: &Path, network: [u8; 32], server: &Server, now: i64) -> Self {
        let key = Sha256::new()
            .chain_update(network)
            .chain_update(server.port.to_be_bytes())
            .chain_update(server.host.as_bytes())
            .chain_update([0])
            .chain_update(server.sni.as_bytes())
            .finalize()
            .into();
        let mut cache = Self {
            key,
            scopes: Vec::new(),
            state: SnapshotState::Unread(Vec::new()),
            revision: 0,
            touched: HashSet::new(),
            dormant: Vec::new(),
            dirty: false,
        };
        if cache.load(dir, now).is_ok() {
            // Unavailable storage must not prevent a new observation session.
            let _ = cache.flush(dir, now);
        }
        cache
    }

    fn load(&mut self, dir: &Path, now: i64) -> Result<()> {
        // Either file may be newer if the other could not be replaced or
        // removed. Wait for both to be readable before trusting either.
        let mut latest = Self::read(&dir.join(ROUTES_FILE))?.unwrap_or_default();
        self.state = if let Some(pending) = Self::read(&dir.join(PENDING_ROUTES))? {
            if pending.revision >= latest.revision {
                latest = pending;
            }
            SnapshotState::Pending
        } else {
            SnapshotState::Main
        };
        self.revision = latest.revision;
        self.scopes = latest.scopes;
        // Upgrade all networks together. A user may not visit some of them
        // again until well after a legacy seven-day deadline.
        for scope in &mut self.scopes {
            scope.routes.retain_mut(|row| {
                self.dirty |= row.expires_ms != 0;
                row.migrate(now)
            });
        }
        Ok(())
    }

    pub fn rows(&self) -> &[Memory] {
        self.scopes
            .iter()
            .find(|s| s.key == self.key)
            .map_or(&[], |s| s.routes.as_slice())
    }

    fn ensure_loaded(&mut self, dir: &Path, now: i64) -> Result<()> {
        if matches!(self.state, SnapshotState::Unread(_)) {
            self.load(dir, now)?;
            let touched = std::mem::take(&mut self.touched);
            self.dormant = self
                .rows()
                .iter()
                .filter(|r| !touched.contains(&route_key(r)))
                .cloned()
                .collect();
        }
        Ok(())
    }

    pub fn defer(&mut self, routes: &[Memory]) {
        if let SnapshotState::Unread(acknowledged) = &mut self.state {
            if acknowledged != routes {
                self.touched.extend(routes.iter().map(route_key));
                acknowledged.clear();
                acknowledged.extend_from_slice(routes);
            }
        } else {
            self.merge_known(routes);
        }
    }

    // A new decision for the same target replaces the old pin. Never bring
    // that old preference back after the replacement is withdrawn.
    fn merge_known(&mut self, routes: &[Memory]) {
        self.dormant.retain(|old| {
            !routes
                .iter()
                .any(|r| r.host == old.host && r.process == old.process)
        });
        self.dormant
            .truncate(MAX_SCOPE_ENTRIES.saturating_sub(routes.len()));
    }

    // Save only withdrawals at teardown. A new candidate may still have
    // been waiting for its delivery acknowledgement or a network check.
    pub fn finish(
        &mut self,
        dir: &Path,
        live: &[Memory],
        revoked: &[Target],
        now: i64,
    ) -> Result<()> {
        let mut routes = match &self.state {
            SnapshotState::Unread(acknowledged) => acknowledged.clone(),
            _ => self.rows().to_vec(),
        };
        self.ensure_loaded(dir, now)?;
        let keep = |r: &Memory| {
            !revoked
                .iter()
                .any(|t| t.host == r.host && t.process == r.process)
        };
        self.dormant.retain(keep);
        routes.retain(|r| live.contains(r) && keep(r));
        self.checkpoint(dir, routes, now)
    }

    pub fn checkpoint(&mut self, dir: &Path, mut routes: Vec<Memory>, now: i64) -> Result<()> {
        if let Err(e) = self.ensure_loaded(dir, now) {
            self.defer(&routes);
            return Err(e);
        }
        self.merge_known(&routes);
        routes.extend_from_slice(&self.dormant);
        if self.rows() != routes {
            self.scopes.retain(|s| s.key != self.key);
            if !routes.is_empty() {
                self.scopes.push(Scope {
                    key: self.key,
                    routes,
                });
            }
            self.dirty = true;
        }
        self.flush(dir, now)
    }

    fn flush(&mut self, dir: &Path, now: i64) -> Result<()> {
        let count = self.scopes.len();
        for scope in &mut self.scopes {
            let before = scope.routes.len();
            scope
                .routes
                .retain(|r| r.expires_ms == 0 || r.expires_ms > now);
            scope.routes.truncate(MAX_SCOPE_ENTRIES);
            self.dirty |= scope.routes.len() != before;
        }
        self.scopes.retain(|s| !s.routes.is_empty());
        self.scopes
            .drain(..self.scopes.len().saturating_sub(MAX_ROUTE_SCOPES));
        self.dirty |= self.scopes.len() != count;
        if !self.dirty && self.state != SnapshotState::Pending {
            return Ok(());
        }
        let revision = self
            .revision
            .checked_add(u64::from(self.dirty))
            .context("分流记录版本异常")?;
        let snapshot = RouteSnapshot {
            revision,
            scopes: &self.scopes,
        };
        let data = platform::protect(&serde_json::to_vec(&snapshot)?)?;
        ensure!(data.len() <= MAX_ROUTE_BYTES, "分流记录过大");
        let pending = dir.join(PENDING_ROUTES);
        let main = dir.join(ROUTES_FILE);
        // Keep an empty, newer main snapshot until the older pending file
        // can be deleted. Otherwise a locked pending file could revive it.
        let result = if self.scopes.is_empty() && self.state == SnapshotState::Main {
            remove_routes(&main)
        } else {
            platform::atomic_write(&main, &data)
        };
        if let Err(err) = result {
            if self.dirty {
                platform::atomic_write(&pending, &data)?;
                self.revision = revision;
                self.state = SnapshotState::Pending;
                self.dirty = false;
            }
            return Err(err);
        }
        self.revision = revision;
        self.dirty = false;
        if self.state == SnapshotState::Pending {
            remove_routes(&pending)?;
            self.state = SnapshotState::Main;
            if self.scopes.is_empty() {
                remove_routes(&main)?;
            }
        }
        Ok(())
    }
}

#[derive(serde::Deserialize, serde::Serialize)]
#[serde(untagged)]
enum SavedTraffic {
    Current {
        total: (Split, Split),
        month: u32,
        monthly: (Split, Split),
    },
    Legacy(Split, Split),
}

pub fn load_traffic(dir: &Path) -> Result<(Traffic, Monthly)> {
    let path = dir.join(TRAFFIC_FILE);
    match fs::metadata(&path) {
        Ok(meta) => ensure!(meta.len() <= 16 * 1024, "累计流量文件异常"),
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Default::default()),
        Err(e) => return Err(e.into()),
    }
    let data = platform::unprotect(&fs::read(path)?)?;
    let ((up, down), key, (m_up, m_down)) = match serde_json::from_slice(&data)? {
        SavedTraffic::Legacy(up, down) => ((up, down), 0, Default::default()),
        SavedTraffic::Current {
            total,
            month,
            monthly,
        } => {
            ensure!((1..=12).contains(&(month % 100)), "本月流量日期异常");
            (total, month, monthly)
        }
    };
    for s in [up, down, m_up, m_down] {
        ensure!(
            Split::new(s.total, s.proxy, s.direct)? == s,
            "累计流量分项不一致"
        );
    }
    ensure!(
        [(m_up, up), (m_down, down)]
            .into_iter()
            .all(|(month, total)| {
                month.total <= total.total
                    && month.proxy <= total.proxy
                    && month.direct <= total.direct
                    && month.other <= total.other
            }),
        "本月流量超出累计流量"
    );
    Ok((
        Traffic {
            up,
            down,
            ..Default::default()
        },
        Monthly {
            key,
            counts: Traffic {
                up: m_up,
                down: m_down,
                ..Default::default()
            },
        },
    ))
}

pub fn save_traffic(dir: &Path, traffic: &Traffic, month: &Monthly) -> Result<()> {
    // Persist only byte counts. No rates, connection data or server identity.
    let data = serde_json::to_vec(&SavedTraffic::Current {
        total: (traffic.up, traffic.down),
        month: month.key,
        monthly: (month.counts.up, month.counts.down),
    })?;
    platform::atomic_write(&dir.join(TRAFFIC_FILE), &platform::protect(&data)?)
}

fn decode_settings(plain: &[u8]) -> Result<Settings> {
    // All per-user records use DPAPI. Check the record type before Serde's
    // defaults could turn an unrelated object into an empty configuration.
    let keys: std::collections::BTreeMap<String, serde::de::IgnoredAny> =
        serde_json::from_slice(plain).context("无法解析已保存的配置")?;
    ensure!(
        !keys.contains_key("format")
            && [
                "server",
                "policy",
                "capture",
                "proxy_port",
                "rules",
                "adaptive",
                "autostart",
                "was_running"
            ]
            .iter()
            .any(|key| keys.contains_key(*key)),
        "配置文件类型不匹配"
    );
    let settings: Settings = serde_json::from_slice(plain).context("无法解析已保存的配置")?;
    settings.normalize_saved()
}

fn encode_settings(settings: &Settings) -> Result<Vec<u8>> {
    let data = serde_json::to_vec(&settings.normalized()?)?;
    let cipher = platform::protect(&data)?;
    ensure!(cipher.len() <= MAX_SETTINGS_BYTES, "配置过大，未保存");
    Ok(cipher)
}

fn read_settings(file: &fs::File) -> Result<Vec<u8>> {
    use std::{io::Read, os::windows::fs::MetadataExt};
    use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
    let meta = file.metadata()?;
    ensure!(
        meta.is_file()
            && meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0
            && meta.len() <= MAX_SETTINGS_BYTES as u64,
        "配置异常，已保留原文件"
    );
    let mut bytes = Vec::new();
    file.take(MAX_SETTINGS_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 == meta.len(), "配置已变更，请重试");
    Ok(bytes)
}

pub fn load(dir: &Path) -> Result<Settings> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;
    let file = match fs::File::options()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(dir.join(FILE))
    {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Settings::default()),
        Err(e) => return Err(e).context("无法读取用户配置"),
    };
    decode_settings(&platform::unprotect(&read_settings(&file)?)?)
}

pub fn save(dir: &Path, settings: &Settings) -> Result<()> {
    platform::atomic_write(&dir.join(FILE), &encode_settings(settings)?)
}

#[cfg(test)]
mod tests;
