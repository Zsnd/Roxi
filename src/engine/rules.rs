//! A manifest switches a complete snapshot of rule files in one operation.
//! Sessions keep independent copies, so updates never mutate in-use data.
use super::{process::Managed, runtime};
use anyhow::{Context, Result, ensure};
use reqwest::blocking::{Client, RequestBuilder};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};
use tempfile::{NamedTempFile, TempDir};

const BUILTIN: &str = "内置 2026-12-24 · 8b754943";
const BUILTIN_REV: &str = "8b7549438a0fcd7d7c925b1d7fc0351402774eb6";
const BUILTIN_UTC: &str = "2026-12-24T10:59:54Z";
const LIMIT: u64 = 8 * 1024 * 1024;

pub(super) struct Provider {
    pub(super) id: &'static str,
    upstream: &'static str,
    pub(super) behavior: &'static str,
    pub(super) exit: &'static str,
    sha256: &'static str,
}

// This order also defines first-match priority. All providers come after
// user rules and before MATCH, the only adaptive routing candidate.
// Google Play's services.googleapis.cn must match Google before the .cn suffix.
pub(super) const PROVIDERS: [Provider; 8] = [
    Provider {
        id: "google",
        upstream: "geosite/google",
        behavior: "domain",
        exit: "HY2",
        sha256: "bbe551351d6cc3e134d461dc50293f636a32c843b3324d2da30745e1eda661a3",
    },
    Provider {
        id: "cn-domain",
        upstream: "geosite/cn",
        behavior: "domain",
        exit: "DIRECT",
        sha256: "85e0713db039749e60644a20be14c02aef650b97178bde7a0625be16c324822e",
    },
    Provider {
        id: "microsoft-cn",
        upstream: "geosite/microsoft@cn",
        behavior: "domain",
        exit: "DIRECT",
        sha256: "ba61438136448454859e2eda5e1c0500a2415e6f794c4b0cdc35d2353b0bc009",
    },
    Provider {
        id: "apple-cn",
        upstream: "geosite/apple-cn",
        behavior: "domain",
        exit: "DIRECT",
        sha256: "ec2428b5d5b56b235631305d605b4007bf7532d67fe264391587826b89f0de19",
    },
    Provider {
        id: "gfw",
        upstream: "geosite/gfw",
        behavior: "domain",
        exit: "HY2",
        sha256: "67681102bc1d58a702289eea4ca7e5ca1e1b5b82d6a7098d3f292cd32bb26cea",
    },
    Provider {
        id: "openai",
        upstream: "geosite/openai",
        behavior: "domain",
        exit: "HY2",
        sha256: "a37e5622d1d596981aadb799b2b20e9eccce02779b7fadb23f6a3574c58be7aa",
    },
    Provider {
        id: "github",
        upstream: "geosite/github",
        behavior: "domain",
        exit: "HY2",
        sha256: "a0e1ab9018ff089483694748dba30d37a54954c855fe330d7e0965b77cb4a546",
    },
    Provider {
        id: "cn-ip",
        upstream: "geoip/cn",
        behavior: "ipcidr",
        exit: "DIRECT",
        sha256: "4eb1cd9f0d95c3fafd0dedf9f4b8b8307b4c4a965d332ad72217f4ad2778c247",
    },
];

pub(super) type RuleFiles = [String; PROVIDERS.len()];
type Pack = [Vec<u8>; PROVIDERS.len()];
type Hashes = BTreeMap<String, String>;

fn load_pack(mut read: impl FnMut(&Provider) -> Result<Vec<u8>>) -> Result<Pack> {
    let mut data = std::array::from_fn(|_| Vec::new());
    for (target, provider) in data.iter_mut().zip(&PROVIDERS) {
        *target = read(provider).with_context(|| format!("规则 {} 读取失败", provider.id))?;
    }
    Ok(data)
}

fn hashes(data: &Pack) -> Hashes {
    PROVIDERS
        .iter()
        .zip(data)
        .map(|(p, bytes)| (p.id.to_owned(), digest(bytes)))
        .collect()
}

#[derive(Serialize, Deserialize, Clone)]
struct Revision {
    sha: String,
    date: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    published_utc: Option<String>,
    #[serde(default)]
    hashes: Hashes,
    // 1.0.6 checked the eight file digests but not their routing decisions.
    #[serde(default)]
    checked_targets: String,
}

#[derive(Default, Serialize, Deserialize)]
struct Manifest {
    active: Option<Revision>,
    backup: Option<Revision>,
}

fn is_hex(s: &str, len: usize) -> bool {
    s.len() == len && s.bytes().all(|b| b.is_ascii_hexdigit())
}

pub(super) fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

impl Revision {
    fn accepted(&self) -> bool {
        self.checked_targets == digest(CASES.as_bytes())
    }

    fn label(&self) -> String {
        format!("{} · {}", self.date, &self.sha[..8])
    }
    fn read(&self, dir: &Path) -> Result<Pack> {
        ensure!(
            is_hex(&self.sha, 40) && self.hashes.len() == PROVIDERS.len(),
            "规则索引格式无效"
        );
        ensure!(
            self.date.len() == 10 && self.date.bytes().all(|b| b.is_ascii_digit() || b == b'-'),
            "规则日期无效"
        );
        load_pack(|provider| {
            let hash = self.hashes.get(provider.id).context("规则索引缺项")?;
            ensure!(is_hex(hash, 64), "规则索引校验值无效");
            let file = dir.join(format!("{hash}.mrs"));
            ensure!(file.metadata()?.len() <= LIMIT, "规则数据过大");
            let bytes = fs::read(file)?;
            ensure!(digest(&bytes) == *hash, "规则数据校验失败");
            Ok(bytes)
        })
    }
}

fn cache(dir: &Path) -> PathBuf {
    // Keep v2 so upgrades can replace older snapshots atomically.
    dir.join("rules").join("v2")
}

fn manifest(root: &Path) -> Manifest {
    fs::read(root.join("active.json"))
        .ok()
        .and_then(|data| serde_json::from_slice(&data).ok())
        .unwrap_or_default()
}

fn current(root: &Path) -> Option<(Revision, Pack)> {
    let stored = manifest(root);
    [stored.active, stored.backup]
        .into_iter()
        .flatten()
        .filter(Revision::accepted)
        .find_map(|s| {
            let data = s.read(root).ok()?;
            Some((s, data))
        })
}

pub fn last_update(dir: &Path) -> Option<SystemTime> {
    let root = cache(dir);
    let _ = manifest(&root)
        .active
        .filter(Revision::accepted)?
        .read(&root)
        .ok()?;
    root.join("active.json").metadata().ok()?.modified().ok()
}

/// GitHub's publication time, independent of when this PC last checked.
pub fn last_publication(dir: &Path) -> Option<SystemTime> {
    let root = cache(dir);
    let active = manifest(&root).active.filter(Revision::accepted)?;
    let utc = active.published_utc.as_deref()?;
    active.read(&root).ok()?;
    publication_time(utc).ok()
}

fn publication_time(utc: &str) -> Result<SystemTime> {
    use windows_sys::Win32::{
        Foundation::{FILETIME, SYSTEMTIME},
        System::Time::SystemTimeToFileTime,
    };
    // GitHub REST normalizes commit timestamps to whole seconds in UTC.
    let pattern = b"0000-00-00T00:00:00Z";
    ensure!(
        utc.len() == pattern.len()
            && utc.bytes().zip(pattern).all(|(ch, &p)| {
                if p == b'0' {
                    ch.is_ascii_digit()
                } else {
                    ch == p
                }
            }),
        "规则源发布时间格式无效"
    );
    let fields = SYSTEMTIME {
        wYear: utc[..4].parse()?,
        wMonth: utc[5..7].parse()?,
        wDay: utc[8..10].parse()?,
        wHour: utc[11..13].parse()?,
        wMinute: utc[14..16].parse()?,
        wSecond: utc[17..19].parse()?,
        ..Default::default()
    };
    let mut file = FILETIME::default();
    // SAFETY: both structures are valid and live for this call. Windows
    // validates the Gregorian calendar fields, including leap days.
    ensure!(
        unsafe { SystemTimeToFileTime(&fields, &mut file) } != 0,
        "规则源发布时间无效"
    );
    let ticks = (u64::from(file.dwHighDateTime) << 32) | u64::from(file.dwLowDateTime);
    // FILETIME starts at 1601-01-01, in units of 100 ns.
    let seconds = (ticks / 10_000_000)
        .checked_sub(11_644_473_600)
        .context("规则源发布时间过早")?;
    Ok(SystemTime::UNIX_EPOCH + Duration::from_secs(seconds))
}

fn reuse_if_current(root: &Path, sha: &str, utc: &str) -> Result<Option<String>> {
    publication_time(utc)?;
    // Strict UTC strings have chronological byte order. The meta branch is
    // force-pushed, so an older API response cannot be detected by ancestry.
    ensure!(utc >= BUILTIN_UTC, "规则源早于内置版本");
    let mut stored = manifest(root);
    let active = stored.active.as_mut().filter(|r| r.read(root).is_ok());
    let current = active
        .as_deref()
        .or_else(|| stored.backup.as_ref().filter(|r| r.read(root).is_ok()));
    if let Some(rev) = current {
        if let Some(previous) = rev.published_utc.as_deref() {
            publication_time(previous)?;
            ensure!(
                utc > previous || (utc == previous && rev.sha == sha),
                "规则源版本已过期"
            );
        } else {
            ensure!(&utc[..10] >= rev.date.as_str(), "规则源版本已过期");
        }
    }
    // Preserve the publication floor above even for a legacy eight-file
    // snapshot, but never skip validation merely because its SHA matches.
    let Some(rev) = active.filter(|r| r.sha == sha && r.accepted()) else {
        return Ok(None);
    };
    rev.published_utc = Some(utc.into());
    let label = rev.label();
    // Persist the check time via manifest mtime and upgrade legacy records.
    atomic(&root.join("active.json"), &serde_json::to_vec(&stored)?)?;
    Ok(Some(label))
}

pub fn rules_version(dir: &Path) -> String {
    current(&cache(dir))
        .map(|(r, _)| r.label())
        .unwrap_or_else(|| {
            if builtin(&runtime()).is_ok() {
                BUILTIN.to_owned()
            } else {
                "缺失或损坏".into()
            }
        })
}

fn builtin(base: &Path) -> Result<Pack> {
    load_pack(|p| {
        // Older updaters require the original ZIP file list.
        let bytes = if p.id == "google" {
            include_bytes!(concat!(env!("OUT_DIR"), "/google.mrs")).to_vec()
        } else {
            fs::read(base.join(format!("{}.mrs", p.id)))?
        };
        ensure!(digest(&bytes) == p.sha256, "内置规则校验失败");
        Ok(bytes)
    })
}

pub(super) fn stage(dir: &Path, work: &Path) -> Result<(RuleFiles, String)> {
    // Keep the version with these exact bytes, even if another update
    // finishes before the running core acknowledges the new configuration.
    let (data, version) = if let Some((revision, data)) = current(&cache(dir)) {
        (data, revision.label())
    } else {
        (
            builtin(&runtime()).context("没有可用规则，请先更新或重新准备运行包")?,
            BUILTIN.to_owned(),
        )
    };
    let mut names = std::array::from_fn(|_| String::new());
    for (name, bytes) in names.iter_mut().zip(data) {
        *name = format!("{}.mrs", digest(&bytes));
        let dest = work.join(&*name);
        if !dest.exists() || fs::read(&dest)? != bytes {
            fs::write(dest, bytes)?;
        }
    }
    Ok((names, version))
}

fn atomic(path: &Path, data: &[u8]) -> Result<()> {
    let mut file = NamedTempFile::new_in(path.parent().context("无效规则路径")?)?;
    file.write_all(data)?;
    file.as_file().sync_all()?;
    file.persist(path)?;
    Ok(())
}

const CASES: &str = include_str!("../../core/tunnel/roxi_targets.csv");

// Use the core's conversion of the actual candidate snapshot. A syntactically
// valid list can still direct Play's handshake and download to different exits.
fn check_targets(matched: &[Option<&Provider>], pinned: bool) -> Result<()> {
    for (line, found) in CASES.lines().zip(matched) {
        let (host, expected) = line.split_once(',').context("回归样本无效")?;
        let want = PROVIDERS
            .iter()
            .find(|p| p.id == expected)
            .context("未知规则组")?;
        let Some(hit) = found else {
            anyhow::bail!("关键域名未命中规则 · {host}，保留原版本")
        };
        ensure!(
            hit.exit == want.exit
                && (!(pinned || host == "services.googleapis.cn") || hit.id == expected),
            "关键域名分流改变 · {host}，保留原版本"
        );
    }
    Ok(())
}

fn match_targets(text: &str, provider: &'static Provider, hits: &mut [Option<&'static Provider>]) {
    // MRS domain conversion produces exact names and +.suffix entries.
    let mut relevant = std::collections::HashMap::<String, Vec<usize>>::new();
    for (index, (line, hit)) in CASES.lines().zip(hits.iter()).enumerate() {
        if hit.is_some() {
            continue;
        }
        let Some((host, _)) = line.split_once(',') else {
            continue;
        };
        relevant.entry(host.to_owned()).or_default().push(index);
        let mut current = host;
        loop {
            relevant
                .entry(format!("+.{current}"))
                .or_default()
                .push(index);
            let Some((_, tail)) = current.split_once('.') else {
                break;
            };
            current = tail;
        }
    }
    for line in text.lines() {
        if let Some(indices) = relevant.get(line) {
            for &i in indices {
                hits[i] = Some(provider);
            }
        }
    }
}

fn activate(
    root: &Path,
    runtime: &super::VerifiedRuntime,
    mut candidate: Revision,
    pack: Pack,
) -> Result<String> {
    ensure!(hashes(&pack) == candidate.hashes, "下载的规则校验不一致");
    let mut hits = vec![None; CASES.lines().count()];
    for (provider, data) in PROVIDERS.iter().zip(&pack) {
        // The converter's output is named by behavior. Isolate runs so
        // providers of the same type cannot reuse stale output.
        let test = TempDir::new_in(root)?;
        let file = format!("{}.mrs", provider.id);
        fs::write(test.path().join(&file), data)?;
        Managed::validate_mrs(&runtime.exe, test.path(), provider.behavior, &file)
            .with_context(|| format!("核心无法读取 {} 规则，保留原版本", provider.id))?;
        if provider.behavior == "domain" {
            let output = test.path().join("domain.check");
            ensure!(
                fs::metadata(&output)?.len() <= 32 * 1024 * 1024,
                "规则展开后过大"
            );
            match_targets(&fs::read_to_string(output)?, provider, &mut hits);
        }
    }
    check_targets(&hits, candidate.sha == BUILTIN_REV)?;
    candidate.checked_targets = digest(CASES.as_bytes());
    let mut old = manifest(root);
    let previous = current(root).map(|(s, _)| s);
    let backup = if previous.as_ref().is_some_and(|s| s.sha == candidate.sha) {
        old.backup.take()
    } else {
        // Retain a complete legacy snapshot for a downgrade. This client
        // never stages a backup unless it passed the current checks.
        previous.or_else(|| {
            old.active
                .as_ref()
                .filter(|r| r.read(root).is_ok())
                .cloned()
        })
    };
    let label = candidate.label();
    for (provider, data) in PROVIDERS.iter().zip(&pack) {
        let hash = &candidate.hashes[provider.id];
        atomic(&root.join(format!("{hash}.mrs")), data)?;
    }
    let next = Manifest {
        active: Some(candidate),
        backup,
    };
    atomic(&root.join("active.json"), &serde_json::to_vec(&next)?)?;
    // Remove only old files referenced by this application's previous manifest.
    for obsolete in [old.active, old.backup].into_iter().flatten() {
        for hash in obsolete.hashes.values() {
            if is_hex(hash, 64)
                && ![&next.active, &next.backup]
                    .into_iter()
                    .flatten()
                    .any(|r| r.hashes.values().any(|h| h == hash))
            {
                let _ = fs::remove_file(root.join(format!("{hash}.mrs")));
            }
        }
    }
    Ok(label)
}

fn update_client(port: Option<u16>) -> Result<Client> {
    // Do not inherit an unrelated PAC or environment proxy. Both metadata
    // and downloads go through the same active Roxi policy.
    let mut client = Client::builder()
        .https_only(true)
        .no_proxy()
        .timeout(Duration::from_secs(20))
        .connect_timeout(Duration::from_secs(7))
        .user_agent(concat!("Roxi/", env!("CARGO_PKG_VERSION")));
    if let Some(port) = port {
        client = client.proxy(reqwest::Proxy::https(format!("http://127.0.0.1:{port}"))?);
    }
    Ok(client.build()?)
}

pub fn update_rules(dir: &Path, proxy_port: Option<u16>) -> Result<String> {
    let root = cache(dir);
    fs::create_dir_all(&root)?;
    let client = update_client(proxy_port)?;
    let meta: Value = client
        .get("https://api.github.com/repos/MetaCubeX/meta-rules-dat/branches/meta")
        .send()?
        .error_for_status()?
        .json()?;
    let sha = meta["commit"]["sha"].as_str().context("规则源缺少版本")?;
    ensure!(is_hex(sha, 40), "规则版本无效");
    let utc = meta["commit"]["commit"]["committer"]["date"]
        .as_str()
        .context("规则源缺少发布时间")?;
    if let Some(label) = reuse_if_current(&root, sha, utc)? {
        return Ok(label);
    }
    // Pin the full snapshot to the same SHA, even if HEAD changes in flight.
    let fetch = |provider: &Provider| -> Result<Vec<u8>> {
        let kind = provider.upstream;
        let raw = format!(
            "https://raw.githubusercontent.com/MetaCubeX/meta-rules-dat/{sha}/geo/{kind}.mrs"
        );
        let api = format!(
            "https://api.github.com/repos/MetaCubeX/meta-rules-dat/contents/geo/{kind}.mrs?ref={sha}"
        );
        // The metadata request already reached api.github.com. Reuse that
        // connection first: the raw host can be unreachable even when the
        // API is available. Retry a complete file, never append a partial body.
        let download = |request: RequestBuilder| -> Result<Vec<u8>> {
            let mut data = Vec::new();
            request
                .timeout(Duration::from_secs(90))
                .send()?
                .error_for_status()?
                .take(LIMIT + 1)
                .read_to_end(&mut data)?;
            // Small service sets such as OpenAI can be below 1 KiB. Check
            // the Zstandard frame here and let the core verify its content.
            ensure!(
                data.len() as u64 <= LIMIT && data.starts_with(&[0x28, 0xb5, 0x2f, 0xfd]),
                "远端规则格式或大小异常"
            );
            Ok(data)
        };
        download(
            client
                .get(api)
                .header("Accept", "application/vnd.github.raw+json"),
        )
        .or_else(|_| download(client.get(raw)))
        .with_context(|| format!("无法下载指定版本的 {kind} 规则"))
    };
    let cached = current(&root)
        .filter(|(rev, _)| rev.sha == sha)
        .map(|(_, pack)| pack)
        .or_else(|| {
            (sha == BUILTIN_REV)
                .then(|| builtin(&runtime()).ok())
                .flatten()
        });
    let pack = if let Some(valid) = cached {
        valid
    } else {
        load_pack(fetch)?
    };
    let candidate = Revision {
        sha: sha.into(),
        date: utc[..10].into(),
        published_utc: Some(utc.into()),
        hashes: hashes(&pack),
        checked_targets: String::new(),
    };
    let runtime = super::verified_exe(false)?;
    activate(&root, &runtime, candidate, pack)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn updater_uses_only_the_selected_loopback_proxy_for_https() -> Result<()> {
        use std::io::{BufRead, BufReader};
        use std::net::TcpListener;
        for active in [false, true] {
            let proxy = TcpListener::bind(("127.0.0.1", 0))?;
            let dest = TcpListener::bind(("127.0.0.1", 0))?;
            let addr = dest.local_addr()?;
            let port = active.then_some(proxy.local_addr()?.port());
            let client = update_client(port)?;
            for path in ["/branches/meta", "/contents/geo/cn.mrs"] {
                let response = client
                    .get(format!("https://{addr}{path}"))
                    .timeout(Duration::from_millis(250))
                    .send();
                assert!(response.is_err());
                proxy.set_nonblocking(true)?;
                dest.set_nonblocking(true)?;
                let proxied = proxy.accept();
                let direct = dest.accept();
                assert_eq!((proxied.is_ok(), direct.is_ok()), (active, !active));
                if let Ok((stream, _)) = proxied {
                    stream.set_read_timeout(Some(Duration::from_secs(1)))?;
                    let mut line = String::new();
                    BufReader::new(stream).read_line(&mut line)?;
                    assert!(line.starts_with(&format!("CONNECT {addr} ")));
                }
            }
        }
        Ok(())
    }
    #[test]
    fn github_time_is_strict_utc() -> Result<()> {
        assert_eq!(
            publication_time("2024-02-29T22:30:00Z")?,
            SystemTime::UNIX_EPOCH + Duration::from_secs(1_709_245_800)
        );
        for invalid in [
            "2026-02-29T02:44:14Z",
            "2026-12-25T24:00:00Z",
            "2026-12-25T00:61:00Z",
            "2026-12-25",
            "2026-12-25T02:44:14+0800",
            "2026-12-25 02:44:14Z",
            "2026-12-25T02:44:+1Z",
            "invalid",
        ] {
            assert!(publication_time(invalid).is_err(), "{invalid}");
        }
        Ok(())
    }

    #[test]
    fn old_two_file_cache_remains_intact_but_is_never_activated() -> Result<()> {
        let dir = TempDir::new()?;
        let legacy_dir = dir.path().join("rules");
        fs::create_dir(&legacy_dir)?;
        let old = serde_json::json!({"active":{
            "sha":"a".repeat(40), "date":"2026-12-25", "domain":digest(b"domain"), "ip":digest(b"ip")
        }}).to_string();
        fs::write(legacy_dir.join("active.json"), &old)?;
        assert_eq!(last_update(dir.path()), None);
        assert_eq!(last_publication(dir.path()), None);
        assert!(current(&cache(dir.path())).is_none());
        assert_eq!(fs::read_to_string(legacy_dir.join("active.json"))?, old);
        Ok(())
    }

    fn write_pack(root: &Path, id: u8) -> Result<Revision> {
        let data = load_pack(|p| Ok(format!("{id}/{}", p.id).into_bytes()))?;
        let hashes = hashes(&data);
        for (p, bytes) in PROVIDERS.iter().zip(data) {
            fs::write(root.join(format!("{}.mrs", hashes[p.id])), bytes)?;
        }
        Ok(Revision {
            sha: format!("{id:040x}"),
            date: "2026-12-25".into(),
            published_utc: None,
            hashes,
            checked_targets: digest(CASES.as_bytes()),
        })
    }

    #[test]
    fn seven_file_snapshot_cannot_skip_the_same_commit_upgrade() -> Result<()> {
        let dir = TempDir::new()?;
        let root = cache(dir.path());
        fs::create_dir_all(&root)?;
        let mut legacy = write_pack(&root, 2)?;
        let utc = "2026-12-25T02:44:14Z";
        legacy.published_utc = Some(utc.into());
        let google = legacy.hashes.remove("google").unwrap();
        fs::remove_file(root.join(format!("{google}.mrs")))?;
        let path = root.join("active.json");
        let old = serde_json::json!({"active":legacy}).to_string();
        fs::write(&path, &old)?;

        assert!(current(&root).is_none());
        assert_eq!(last_update(dir.path()), None);
        assert_eq!(last_publication(dir.path()), None);
        assert!(reuse_if_current(&root, &legacy.sha, utc)?.is_none());
        assert_eq!(fs::read_to_string(&path)?, old);

        // A valid backup must supply the entire snapshot, including Google.
        let backup = write_pack(&root, 1)?;
        fs::write(
            path,
            serde_json::json!({"active":legacy,"backup":backup}).to_string(),
        )?;
        let (revision, pack) = current(&root).unwrap();
        assert_eq!(revision.sha, backup.sha);
        assert_eq!(hashes(&pack), backup.hashes);
        Ok(())
    }

    #[test]
    fn legacy_eight_files_require_validation_even_for_the_same_commit() -> Result<()> {
        let dir = TempDir::new()?;
        let root = cache(dir.path());
        fs::create_dir_all(&root)?;
        let mut legacy = write_pack(&root, 2)?;
        let utc = "2026-12-25T02:44:14Z";
        legacy.published_utc = Some(utc.into());
        let path = root.join("active.json");
        let mut old = serde_json::json!({"active":legacy});
        old["active"]
            .as_object_mut()
            .unwrap()
            .remove("checked_targets");
        let original = serde_json::to_vec(&old)?;
        fs::write(&path, &original)?;
        assert!(current(&root).is_none());
        assert!(last_update(dir.path()).is_none());
        assert!(last_publication(dir.path()).is_none());
        assert!(reuse_if_current(&root, &legacy.sha, utc)?.is_none());
        assert!(reuse_if_current(&root, &legacy.sha, "2026-12-25T02:44:13Z").is_err());
        assert_eq!(fs::read(&path)?, original);
        assert_eq!(hashes(&legacy.read(&root)?), legacy.hashes);

        let backup = write_pack(&root, 1)?;
        old["backup"] = serde_json::to_value(&backup)?;
        fs::write(&path, serde_json::to_vec(&old)?)?;
        assert_eq!(current(&root).unwrap().0.sha, backup.sha);
        old["backup"]["checked_targets"] = "earlier fixtures".into();
        fs::write(&path, serde_json::to_vec(&old)?)?;
        assert!(current(&root).is_none());
        Ok(())
    }

    #[test]
    fn publication_is_reused_only_for_the_complete_snapshot() -> Result<()> {
        let dir = TempDir::new()?;
        let root = cache(dir.path());
        fs::create_dir_all(&root)?;
        let revision = write_pack(&root, 1)?;
        let sha = revision.sha.clone();
        fs::write(
            root.join("active.json"),
            serde_json::json!({"active":revision}).to_string(),
        )?;
        assert!(last_update(dir.path()).is_some());
        assert_eq!(last_publication(dir.path()), None);
        let utc = "2026-12-25T02:44:14Z";
        assert!(reuse_if_current(&root, &sha, utc)?.is_some());
        assert_eq!(
            last_publication(dir.path()),
            Some(SystemTime::UNIX_EPOCH + Duration::from_secs(1_798_166_654))
        );
        let other = "b".repeat(40);
        assert!(reuse_if_current(&root, &other, "2026-12-25T02:44:13Z").is_err());
        assert!(reuse_if_current(&root, &other, "2026-12-25T02:44:15Z")?.is_none());
        for hash in revision.hashes.values() {
            let file = root.join(format!("{hash}.mrs"));
            let bytes = fs::read(&file)?;
            fs::write(&file, b"wrong")?;
            assert_eq!(last_publication(dir.path()), None);
            assert!(reuse_if_current(&root, &sha, utc)?.is_none());
            fs::write(&file, bytes)?;
        }
        Ok(())
    }

    #[test]
    fn stale_branch_older_than_packaged_data_is_rejected() -> Result<()> {
        let root = TempDir::new()?;
        assert!(reuse_if_current(root.path(), &"c".repeat(40), "2026-12-24T10:59:53Z").is_err());
        Ok(())
    }

    #[test]
    fn missing_google_suffix_cannot_fall_through_to_domestic() {
        let mut hits = vec![None; CASES.lines().count()];
        match_targets("+.googleapis.com\n", &PROVIDERS[0], &mut hits);
        match_targets("+.cn\n", &PROVIDERS[1], &mut hits);
        assert_eq!(hits[0].unwrap().id, "cn-domain");
        assert!(
            check_targets(&hits, false)
                .unwrap_err()
                .to_string()
                .contains("services.googleapis.cn")
        );
    }

    #[test]
    fn corrupt_service_provider_reverts_the_whole_pack() -> Result<()> {
        let root = TempDir::new()?;
        let active = write_pack(root.path(), 2)?;
        let backup = write_pack(root.path(), 1)?;
        let index = Manifest {
            active: Some(active.clone()),
            backup: Some(backup.clone()),
        };
        atomic(
            &root.path().join("active.json"),
            &serde_json::to_vec(&index)?,
        )?;
        assert_eq!(current(root.path()).unwrap().0.sha, active.sha);
        fs::write(
            root.path().join(format!("{}.mrs", active.hashes["openai"])),
            b"damaged",
        )?;
        let (revision, pack) = current(root.path()).unwrap();
        assert_eq!(revision.sha, backup.sha);
        assert_eq!(hashes(&pack), backup.hashes);
        Ok(())
    }

    #[test]
    #[ignore = "Offline conversion using the prepared Roxi runtime. No listeners or adapter changes."]
    fn offline_pack_validates_small_service_lists_and_rejects_corruption() -> Result<()> {
        let dir = TempDir::new()?;
        let stage_dir = TempDir::new()?;
        let root = cache(dir.path());
        fs::create_dir_all(&root)?;
        let pack = builtin(&runtime())?;
        assert!(pack.iter().any(|p| p.len() < 1024));
        let revision = Revision {
            sha: BUILTIN_REV.into(),
            date: BUILTIN_UTC[..10].into(),
            published_utc: Some(BUILTIN_UTC.into()),
            hashes: hashes(&pack),
            checked_targets: String::new(),
        };
        let exe = super::super::verified_exe(false)?;
        let mut legacy = revision.clone();
        legacy.hashes.remove("google");
        fs::write(
            root.join("active.json"),
            serde_json::json!({"active":legacy}).to_string(),
        )?;
        let (names, fallback) = stage(dir.path(), stage_dir.path())?;
        assert_eq!(fallback, BUILTIN);
        assert_eq!(PROVIDERS[0].id, "google");
        Managed::validate_mrs(&exe.exe, stage_dir.path(), "domain", &names[0])?;
        let domains = fs::read_to_string(stage_dir.path().join("domain.check"))?;
        for suffix in ["+.googleapis.cn", "+.xn--ngstr-lra8j.com"] {
            assert!(domains.lines().any(|line| line == suffix), "{suffix}");
        }
        let version = activate(&root, &exe, revision.clone(), pack.clone())?;
        assert!(current(&root).unwrap().0.accepted());
        assert!(reuse_if_current(&root, BUILTIN_REV, BUILTIN_UTC)?.is_some());
        let (staged, label) = stage(dir.path(), stage_dir.path())?;
        assert_eq!(label, version);
        for (file, data) in staged.iter().zip(&pack) {
            assert_eq!(fs::read(stage_dir.path().join(file))?, *data);
        }
        let mut bad = pack;
        let slot = PROVIDERS.iter().position(|p| p.id == "github").unwrap();
        bad[slot].fill(0);
        let broken = Revision {
            sha: "b".repeat(40),
            hashes: hashes(&bad),
            ..revision.clone()
        };
        assert!(activate(&root, &exe, broken, bad).is_err());
        assert_eq!(current(&root).unwrap().0.sha, revision.sha);
        Ok(())
    }

    #[test]
    #[ignore = "Requires staged runtime and access to the official MetaCubeX rule source"]
    fn real_update_validates_all_files_and_rejects_corruption() -> Result<()> {
        let dir = TempDir::new()?;
        let version = update_rules(dir.path(), None)?;
        assert_eq!(version, rules_version(dir.path()));
        assert!(last_update(dir.path()).is_some());
        assert!(last_publication(dir.path()).is_some());
        let root = cache(dir.path());
        let (mut rev, mut data) = current(&root).unwrap();
        data.last_mut().unwrap().fill(0);
        rev.hashes = hashes(&data);
        assert!(activate(&root, &super::super::verified_exe(false)?, rev, data).is_err());
        assert_eq!(version, rules_version(dir.path()));
        Ok(())
    }
}
