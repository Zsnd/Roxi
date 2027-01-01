//! Diagnostics and backups share the file picker, never the exported content.
//! Only the controller commits a restored profile after user confirmation.
mod diagnostic;
mod dialog;
pub use diagnostic::{Issue, classify, diagnostics};

use crate::{
    model::{Capture, Policy, Rule, Server, Settings},
    platform,
};
use anyhow::{Context, Result, anyhow, ensure};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{self, Read, Write},
    os::windows::fs::OpenOptionsExt,
    path::{Component, Path, Prefix},
};
use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;

const LIMIT: u64 = 4 * 1024 * 1024;

#[derive(Clone, Copy)]
enum Kind {
    Backup,
    Diagnostic,
}

impl Kind {
    fn extension(self) -> &'static str {
        match self {
            Self::Backup => "roxi",
            Self::Diagnostic => "txt",
        }
    }

    fn validate(self, path: &Path) -> Result<()> {
        // Reject device namespaces and alternate streams before creating anything.
        ensure!(
            path.is_absolute()
                && matches!(path.components().next(), Some(Component::Prefix(p))
                    if matches!(p.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)))
                && !path
                    .components()
                    .any(|c| matches!(c, Component::Normal(part)
                    if part.as_encoded_bytes().contains(&b':'))),
            "请选择本机文件"
        );
        ensure!(
            path.extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case(self.extension())),
            "请选择 .{} 文件",
            self.extension()
        );
        Ok(())
    }
}

fn write_file(path: &Path, kind: Kind, data: &[u8]) -> Result<()> {
    kind.validate(path)?;
    let parent = path.parent().context("保存位置无效")?;
    let mut temp = tempfile::NamedTempFile::new_in(parent).context("无法在所选位置保存文件")?;
    temp.write_all(data).context("写入失败")?;
    temp.as_file().sync_all().context("写入失败")?;
    // Even if a target appeared while the dialog was open, don't replace it.
    temp.persist_noclobber(path)
        .map_err(|err| match err.error.kind() {
            io::ErrorKind::AlreadyExists => anyhow!("文件已存在，请换一个文件名"),
            _ => anyhow!("无法保存，请更换文件名或保存位置"),
        })?;
    Ok(())
}

/// Intentionally omit traffic, endpoint observations, OS state and startup intent.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Backup {
    format: String,
    #[serde(deserialize_with = "Deserialize::deserialize")]
    server: Option<Server>,
    #[serde(default)]
    backups: Vec<Server>,
    #[serde(default)]
    auto_switch: bool,
    policy: Policy,
    capture: Capture,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    proxy_port: Option<u16>,
    adaptive: bool,
    rules: Vec<Rule>,
}

const FORMAT: &str = "Roxi/config/1";
fn encrypt(settings: &Settings) -> Result<Vec<u8>> {
    let s = settings
        .normalized()
        .map_err(|_| anyhow!("配置无效，请先检查设置"))?;
    let config = Backup {
        format: FORMAT.into(),
        server: s.server,
        backups: s.backups,
        auto_switch: s.auto_switch,
        policy: s.policy,
        capture: s.capture,
        proxy_port: Some(s.proxy_port),
        adaptive: s.adaptive,
        rules: s.rules,
    };
    let bytes = serde_json::to_vec(&config)?;
    let data = platform::protect(&bytes)?;
    ensure!(data.len() as u64 <= LIMIT, "备份过大");
    Ok(data)
}

fn load(path: &Path, current: &Settings) -> Result<Settings> {
    Kind::Backup.validate(path)?;
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .context("无法打开备份")?;
    let meta = file.metadata()?;
    ensure!(
        meta.is_file() && meta.len() <= LIMIT,
        "请选择有效的 Roxi 备份"
    );
    let mut data = Vec::new();
    file.take(LIMIT + 1)
        .read_to_end(&mut data)
        .context("无法读取备份")?;
    ensure!(data.len() as u64 <= LIMIT, "备份过大");
    let plain = platform::unprotect(&data)
        .map_err(|_| anyhow!("无法解密，请使用本机原 Windows 账户的备份"))?;
    let backup: Backup = serde_json::from_slice(&plain).map_err(|_| anyhow!("备份格式无效"))?;
    ensure!(backup.format == FORMAT, "不支持此备份版本");
    Settings {
        server: backup.server,
        backups: backup.backups,
        auto_switch: backup.auto_switch,
        policy: backup.policy,
        capture: backup.capture,
        proxy_port: backup.proxy_port.unwrap_or(current.proxy_port),
        adaptive: backup.adaptive,
        rules: backup.rules,
        autostart: current.autostart,
        was_running: current.was_running,
    }
    .normalized()
    .map_err(|_| anyhow!("备份中的配置无效，原配置未变更"))
}

/// Save exactly the report already visible in the read-only preview.
pub fn export_diagnostics(preview: &str) -> Result<bool> {
    let Some(path) = dialog::select(Kind::Diagnostic, true)? else {
        return Ok(false);
    };
    write_file(&path, Kind::Diagnostic, preview.as_bytes())?;
    Ok(true)
}

pub fn backup(settings: &Settings) -> Result<bool> {
    let Some(path) = dialog::select(Kind::Backup, true)? else {
        return Ok(false);
    };
    write_file(&path, Kind::Backup, &encrypt(settings)?)?;
    Ok(true)
}

pub fn restore(current: &Settings) -> Result<Option<Settings>> {
    dialog::select(Kind::Backup, false)?
        .map(|path| load(&path, current))
        .transpose()
}

#[cfg(test)]
mod tests;
