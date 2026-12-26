//! Preserve the current user's RouteX files during the first launch of Roxi.

use anyhow::{Context, Result, bail, ensure};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, OpenOptions},
    io,
    os::windows::{
        ffi::OsStrExt,
        fs::{MetadataExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_DELETE, FILE_SHARE_READ,
    MOVEFILE_WRITE_THROUGH, MoveFileExW,
};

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

// Called with BOTH instance locks held. A crash after publishing the profile
// can leave two active journals, so retry this comparison on later launches.
// Only retire a byte-identical copy, and never overwrite a previous backup.
fn retire_migrated_journal(legacy: &Path, current: &Path) -> Result<()> {
    let old = legacy.join("network-v1.dpapi");
    let new = current.join("network-v1.dpapi");
    if !exists(&old, false)? || !exists(&new, false)? {
        return Ok(());
    }
    let journal = |path: &Path, active: bool| -> Result<_> {
        let mut file = OpenOptions::new()
            .read(true)
            .write(active)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .share_mode(if active {
                FILE_SHARE_READ
            } else {
                FILE_SHARE_READ | FILE_SHARE_DELETE
            })
            .open(path)?;
        let meta = file.metadata()?;
        ensure!(
            meta.is_file() && meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0,
            "网络记录路径异常"
        );
        let mut hash = Sha256::new();
        let size = io::copy(&mut file, &mut hash)?;
        Ok((file, size, hash.finalize()))
    };
    let (_original, len, old_hash) = journal(&old, false)?;
    let (copy, copied, new_hash) = journal(&new, true)?;
    if len == 0 || len != copied || old_hash != new_hash {
        return Ok(());
    }
    copy.sync_all()?;
    let backup = legacy.join(format!(
        "network-v1.migrated-{}.dpapi",
        uuid::Uuid::new_v4()
    ));
    let wide = |path: &Path| {
        path.as_os_str()
            .encode_wide()
            .chain(Some(0))
            .collect::<Vec<_>>()
    };
    // SAFETY: both paths are NUL-terminated and valid during this call.
    if unsafe {
        MoveFileExW(
            wide(&old).as_ptr(),
            wide(&backup).as_ptr(),
            MOVEFILE_WRITE_THROUGH,
        )
    } == 0
    {
        return Err(io::Error::last_os_error().into());
    }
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
    if previous.is_some() {
        retire_migrated_journal(&legacy, &dir).context("无法核对旧版网络记录，已保留原文件。")?;
    }
    Ok(Some(Profile {
        dir,
        _active: active,
        _legacy: previous,
    }))
}

#[cfg(test)]
mod tests;
