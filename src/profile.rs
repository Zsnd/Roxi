//! Preserve the current user's RouteX files during the first launch of Roxi.

use anyhow::{Context, Result, bail, ensure};
use std::{
    fs::{self, OpenOptions},
    io,
    os::windows::fs::MetadataExt,
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;

pub(crate) struct Profile {
    pub dir: PathBuf,
    _active: fs::File,
    _legacy: Option<fs::File>,
}

const PROTECTED: &[&str] = &[
    "settings.dpapi",
    "traffic-v1.dpapi",
    "adaptive-v1.dpapi",
    "adaptive-pending-v1.dpapi",
    "network-v1.dpapi",
];

// An elevated recovery launch must not follow a junction inside the old
// profile or mistake a sharing violation for a missing file.
fn exists(path: &Path, directory: bool) -> Result<bool> {
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e.into()),
    };
    ensure!(
        meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0
            && if directory {
                meta.is_dir()
            } else {
                meta.is_file()
            },
        "用户目录含有链接或异常文件，已停止迁移"
    );
    Ok(true)
}

fn copy_rules(source: &Path, stage: &Path) -> Result<()> {
    for folder in ["rules", "rules/v2"] {
        let dir = source.join(folder);
        if !exists(&dir, true)? {
            break;
        }
        let dest = stage.join(folder);
        fs::create_dir(&dest)?;
        for item in fs::read_dir(&dir)? {
            let entry = item?;
            let path = entry.path();
            if entry.file_name() == "active.json"
                || path.extension().is_some_and(|ext| ext == "mrs")
            {
                ensure!(exists(&path, false)?, "旧版规则快照不完整");
                fs::copy(&path, dest.join(entry.file_name()))?;
            }
        }
    }
    Ok(())
}

fn migrate(local: &Path, source: &Path, dir: &Path) -> Result<()> {
    // The destination itself is the completion marker. Never repopulate a
    // deleted adaptive cache or replay a recovery journal on later launches.
    let already_exists = exists(dir, true)?;
    if already_exists && fs::read_dir(dir)?.next().transpose()?.is_some() {
        return Ok(());
    }
    let staging = tempfile::Builder::new()
        .prefix(".Roxi-")
        .tempdir_in(local)?;
    for name in PROTECTED {
        let file = source.join(name);
        if exists(&file, false)? {
            fs::copy(file, staging.path().join(name))?;
        }
    }
    copy_rules(source, staging.path())?;
    // Same-volume rename publishes the entire profile. Any error before
    // this point leaves the original bytes and the next retry intact.
    if already_exists {
        fs::remove_dir(dir)?;
    }
    fs::rename(staging.path(), dir)?;
    let _ = staging.keep();
    Ok(())
}

fn acquire(dir: &Path, elevated: bool, autostart: bool) -> Result<Option<fs::File>> {
    fs::create_dir_all(dir)?;
    let lock = dir.join("instance.lock");
    exists(&lock, false)?;
    let handle = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(lock)?;
    let deadline = Instant::now() + Duration::from_secs(45);
    loop {
        match handle.try_lock() {
            Ok(()) => return Ok(Some(handle)),
            Err(fs::TryLockError::WouldBlock) if elevated && Instant::now() < deadline => {
                thread::sleep(Duration::from_millis(100))
            }
            Err(fs::TryLockError::WouldBlock) => {
                if !autostart
                    && let Err(e) = fs::File::create_new(dir.join("show-window"))
                    && e.kind() != io::ErrorKind::AlreadyExists
                {
                    return Err(e.into());
                }
                return Ok(None);
            }
            Err(e) => return Err(e.into()),
        }
    }
}

pub(crate) fn open(local: &Path, elevated: bool, login: bool) -> Result<Option<Profile>> {
    let dir = local.join("Roxi");
    let legacy = local.join("RouteX");
    let has_current = exists(&dir, true)?;
    // Hold both instance locks for the full session, including network
    // cleanup. A clean install never creates a RouteX directory.
    let previous = if exists(&legacy, true)? {
        let Some(guard) = acquire(&legacy, elevated, true)? else {
            // Another Roxi instance owns both locks. Notify only that window.
            if login
                || (has_current
                    && exists(&dir.join("instance.lock"), false)?
                    && acquire(&dir, false, false)?.is_none())
            {
                return Ok(None);
            }
            bail!("请先从托盘退出旧版 RouteX，再打开 Roxi。");
        };
        migrate(local, &legacy, &dir).context("无法迁移旧版数据。原文件已保留，请稍后重试。")?;
        Some(guard)
    } else {
        None
    };
    let Some(active) = acquire(&dir, elevated, login)? else {
        return Ok(None);
    };
    Ok(Some(Profile {
        dir,
        _active: active,
        _legacy: previous,
    }))
}

#[cfg(test)]
mod tests;
