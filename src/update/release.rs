//! The repository, platform, and artifact names are fixed by the application.
//! Never follow a URL from an imported profile or a free-form release body.
use anyhow::{Context, Result, ensure};
use reqwest::{
    StatusCode,
    blocking::{Client, Response},
    redirect::Policy,
};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{Read, Seek, Write},
    time::Duration,
};

const LATEST: &str = "https://api.github.com/repos/Zsnd/Roxi/releases/latest";
const DOWNLOAD: &str = "https://github.com/Zsnd/Roxi/releases/download";
const LIMIT: u64 = 192 << 20;

pub(super) struct Release {
    pub version: String,
    tag: String,
    archive: String,
    size: u64,
    checksum_size: u64,
    signature_size: u64,
    digest: Option<String>,
}

pub(super) fn numbers(version: &str) -> Result<[u16; 3]> {
    let mut parts = version.split('.');
    let mut numbers = [0; 3];
    for n in &mut numbers {
        let s = parts.next().context("版本号无效")?;
        *n = s.parse().context("版本号无效")?;
        ensure!(s == n.to_string(), "版本号无效");
    }
    ensure!(parts.next().is_none(), "版本号无效");
    Ok(numbers)
}

// The installed version is compiled into the running client. Only the
// installed side may be a prerelease. Remote tags must be stable triples.
pub(super) fn newer_stable(version: &str, current: &str) -> Result<bool> {
    let (installed, preview) = current
        .split_once('-')
        .map_or((current, false), |(base, _)| (base, true));
    let target = numbers(version)?;
    let local = numbers(installed)?;
    Ok(target > local || (preview && target == local))
}

fn valid_hash(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

pub(super) fn parse(metadata: &Value, current: &str) -> Result<Option<Release>> {
    let preview = metadata["prerelease"].as_bool().context("发行状态无效")?;
    let draft = metadata["draft"].as_bool().context("发行状态无效")?;
    if preview || draft {
        return Ok(None);
    }
    let tag = metadata["tag_name"].as_str().context("缺少版本号")?;
    let version = tag.strip_prefix('v').unwrap_or(tag);
    if !newer_stable(version, current)? {
        return Ok(None);
    }
    let assets = metadata["assets"].as_array().context("缺少发行文件")?;
    let asset = |name: &str, limit: u64| -> Result<(&Value, u64)> {
        let mut found = assets.iter().filter(|v| v["name"] == name);
        let entry = found.next().context("新版正在发布，请稍后重试")?;
        let size = entry["size"].as_u64().context("发行文件大小异常")?;
        ensure!(
            found.next().is_none()
                && entry["state"] == "uploaded"
                && (1..=limit).contains(&size)
                && entry["browser_download_url"] == format!("{DOWNLOAD}/{tag}/{name}"),
            "发行文件来源、名称或大小异常"
        );
        Ok((entry, size))
    };
    let archive = format!("Roxi-{version}-windows-x64.zip");
    let (entry, size) = asset(&archive, LIMIT)?;
    let (_, checksum_size) = asset(&format!("{archive}.sha256"), 1024)?;
    let (_, signature_size) = asset(&format!("{archive}.sig"), 1024)?;
    let digest = if entry["digest"].is_null() {
        None
    } else {
        let digest = entry["digest"]
            .as_str()
            .and_then(|d| d.strip_prefix("sha256:"))
            .filter(|s| valid_hash(s))
            .context("发行文件摘要无效")?;
        Some(digest.to_owned())
    };
    Ok(Some(Release {
        version: version.into(),
        tag: tag.into(),
        archive,
        size,
        checksum_size,
        signature_size,
        digest,
    }))
}

impl Release {
    pub(super) fn checksum(&self, sidecar: &[u8]) -> Result<String> {
        let mut words = std::str::from_utf8(sidecar)?.split_ascii_whitespace();
        let hash = words
            .next()
            .filter(|s| valid_hash(s))
            .context("校验文件内容无效")?;
        ensure!(
            words.next() == Some(self.archive.as_str())
                && words.next().is_none()
                && self
                    .digest
                    .as_ref()
                    .is_none_or(|s| s.eq_ignore_ascii_case(hash)),
            "更新包校验信息不一致"
        );
        Ok(hash.to_ascii_lowercase())
    }

    pub(super) fn download(&self, client: &Client, file: File) -> Result<File> {
        let url = format!("{DOWNLOAD}/{}/{}", self.tag, self.archive);
        let checksum = client
            .get(format!("{url}.sha256"))
            .send()?
            .error_for_status()?;
        let raw = small_body(checksum, self.checksum_size)?;
        ensure!(raw.len() as u64 == self.checksum_size, "校验文件长度无效");
        let expected = self.checksum(&raw)?;
        // Verify the publisher before requesting or executing the archive.
        let signature = client
            .get(format!("{url}.sig"))
            .send()?
            .error_for_status()?;
        let bytes = small_body(signature, self.signature_size)?;
        ensure!(
            bytes.len() as u64 == self.signature_size,
            "签名文件长度无效"
        );
        super::signature::verify(&self.version, self.size, &expected, &bytes)?;
        let response = client
            .get(url)
            .timeout(Duration::from_secs(240))
            .send()?
            .error_for_status()?;
        ensure!(
            response.content_length().is_none_or(|n| n == self.size),
            "更新包长度无效"
        );
        self.verify(response, file, &expected)
    }

    pub(super) fn verify(&self, source: impl Read, mut file: File, expected: &str) -> Result<File> {
        let mut reader = source.take(self.size + 1);
        let mut hasher = Sha256::new();
        let mut buf = [0; 64 * 1024];
        let mut count = 0;
        loop {
            let n = reader.read(&mut buf)?;
            if n == 0 {
                break;
            }
            file.write_all(&buf[..n])?;
            hasher.update(&buf[..n]);
            count += n as u64;
        }
        ensure!(
            count == self.size && format!("{:x}", hasher.finalize()) == expected,
            "更新包校验失败"
        );
        file.rewind()?;
        Ok(file)
    }
}

fn small_body(response: Response, limit: u64) -> Result<Vec<u8>> {
    let mut body = Vec::new();
    response.take(limit + 1).read_to_end(&mut body)?;
    ensure!(body.len() as u64 <= limit, "更新信息过大");
    Ok(body)
}

pub(super) fn latest(proxy: Option<u16>) -> Result<(Client, Option<Release>)> {
    let mut builder = Client::builder()
        .https_only(true)
        .no_proxy()
        .timeout(Duration::from_secs(25))
        .connect_timeout(Duration::from_secs(8))
        .user_agent(concat!("Roxi/", env!("CARGO_PKG_VERSION")))
        .redirect(Policy::custom(|a| {
            let url = a.url();
            if a.previous().len() < 4
                && url.scheme() == "https"
                && url.port().is_none()
                && url.username().is_empty()
                && url.password().is_none()
                && matches!(
                    url.host_str(),
                    Some(
                        "github.com"
                            | "api.github.com"
                            | "release-assets.githubusercontent.com"
                            | "objects.githubusercontent.com"
                    )
                )
            {
                a.follow()
            } else {
                a.error("更新文件重定向异常")
            }
        }));
    if let Some(port) = proxy {
        builder = builder.proxy(reqwest::Proxy::https(format!("http://127.0.0.1:{port}"))?);
    }
    let client = builder.build()?;
    let response = client.get(LATEST).send().context("无法连接 GitHub")?;
    if response.status() == StatusCode::NOT_FOUND {
        return Ok((client, None));
    }
    let metadata = small_body(
        response
            .error_for_status()
            .context("无法获取 GitHub 发行信息")?,
        1 << 20,
    )?;
    let release = parse(
        &serde_json::from_slice(&metadata).context("发行信息无效")?,
        env!("CARGO_PKG_VERSION"),
    )?;
    Ok((client, release))
}
