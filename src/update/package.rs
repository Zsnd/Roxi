//! Shared by the offline installer and the in-app updater.
use super::{AtomicBool, active};
use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{self, Read, Seek, Write},
    os::windows::{
        fs::{MetadataExt, OpenOptionsExt},
        process::CommandExt,
    },
    path::Path,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Storage::FileSystem::{
        FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
        FILE_SHARE_READ, FILE_SHARE_WRITE,
    },
    System::Threading::CREATE_NO_WINDOW,
};

pub(crate) const FILES: &[&str] = &[
    "Roxi.exe",
    "USAGE.md",
    "runtime/mihomo.exe",
    "runtime/mihomo-source.tar.gz",
    "runtime/wintun.dll",
    "runtime/cn-domain.mrs",
    "runtime/microsoft-cn.mrs",
    "runtime/apple-cn.mrs",
    "runtime/gfw.mrs",
    "runtime/openai.mrs",
    "runtime/github.mrs",
    "runtime/cn-ip.mrs",
    "runtime/Mihomo-LICENSE.txt",
    "runtime/Rules-LICENSE.txt",
    "runtime/Wintun-LICENSE.txt",
    "runtime/SOURCES.txt",
];

/// Symlink metadata is required even for a missing target behind a junction.
pub(crate) fn exists(path: &Path, directory: bool) -> Result<bool> {
    let meta = match path.symlink_metadata() {
        Ok(v) => v,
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
        "安装路径含有链接或异常文件"
    );
    Ok(true)
}

// Hold directory handles across operations that otherwise have a race
// between inspecting a path and using it. Deny writes to pinned file data.
pub(crate) fn pin(path: &Path, directory: bool) -> Result<File> {
    let file = File::options()
        .read(true)
        .share_mode(if directory {
            FILE_SHARE_READ | FILE_SHARE_WRITE
        } else {
            FILE_SHARE_READ
        })
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let meta = file.metadata()?;
    ensure!(
        meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0
            && if directory {
                meta.is_dir()
            } else {
                meta.is_file()
            },
        "程序路径异常"
    );
    Ok(file)
}

fn pin_payload(root: &Path) -> Result<Vec<File>> {
    let mut handles = vec![pin(root, true)?, pin(&root.join("runtime"), true)?];
    for name in FILES {
        handles.push(pin(&root.join(name), false)?);
    }
    Ok(handles)
}

pub(crate) fn extract<R: Read + Seek>(archive: R, version: &str, dest: &Path) -> Result<String> {
    unpack(archive, version, dest, &AtomicBool::new(false))
}

pub(super) fn unpack(
    archive: impl Read + Seek,
    version: &str,
    dest: &Path,
    cancel: &AtomicBool,
) -> Result<String> {
    active(cancel)?;
    let _directory = pin(dest, true)?;
    ensure!(
        exists(dest, true)? && fs::read_dir(dest)?.next().is_none(),
        "解包目录非空"
    );
    let mut zip = zip::ZipArchive::new(archive)?;
    let folder = format!("Roxi-{version}-windows-x64/");
    ensure!(zip.len() == FILES.len(), "安装包文件数异常");
    let mut seen = [false; FILES.len()];
    let mut hashes = [[0u8; 32]; FILES.len()];
    let mut total = 0;
    let runtime = dest.join("runtime");
    fs::create_dir(&runtime)?;
    let _runtime = pin(&runtime, true)?;
    for i in 0..zip.len() {
        active(cancel)?;
        let mut entry = zip.by_index(i)?;
        // Match raw bytes; never join a path supplied by the archive.
        let name = entry
            .name_raw()
            .strip_prefix(folder.as_bytes())
            .context("安装包版本或架构不符")?;
        let pos = FILES
            .iter()
            .position(|file| file.as_bytes() == name)
            .context("安装包包含额外路径")?;
        let size = entry.size();
        ensure!(
            !seen[pos]
                && entry.is_file()
                && !entry.encrypted()
                && entry
                    .unix_mode()
                    .is_none_or(|m| matches!(m & 0o170000, 0 | 0o100000))
                && (1..=192 << 20).contains(&size),
            "安装包文件无效"
        );
        seen[pos] = true;
        total += size;
        ensure!(total <= 320 << 20, "安装包展开后过大");
        let to = dest.join(FILES[pos]);
        let mut out = File::create_new(to)?;
        let mut reader = entry.by_ref().take(size + 1);
        let mut hasher = Sha256::new();
        let mut buffer = [0; 65536];
        let mut written = 0;
        loop {
            active(cancel)?;
            let n = reader.read(&mut buffer)?;
            if n == 0 {
                break;
            }
            out.write_all(&buffer[..n])?;
            hasher.update(&buffer[..n]);
            written += n as u64;
        }
        ensure!(written == size, "安装包内容不完整");
        hashes[pos] = hasher.finalize().into();
        out.sync_all()?;
    }
    Ok(format!("{:x}", Sha256::digest(hashes.as_flattened())))
}

pub(crate) fn self_test(dir: &Path, expected: &str) -> Result<()> {
    test_staged(dir, expected, &AtomicBool::new(false))
}

pub(super) fn test_staged(dir: &Path, expected: &str, cancel: &AtomicBool) -> Result<()> {
    active(cancel)?;
    let _handles = pin_payload(dir)?;
    ensure!(super::handoff::manifest(dir)? == expected, "新版文件已变更");
    active(cancel)?;
    // Keep ownership of the smoke test's temporary profile even when the
    // child is terminated before it can run its own cleanup.
    let scratch = tempfile::tempdir()?;
    let mut child = Command::new(dir.join("Roxi.exe"))
        .arg("--self-test")
        .env("TEMP", scratch.path())
        .env("TMP", scratch.path())
        .current_dir(dir)
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    wait_self_test(&mut child, cancel)
}

pub(super) fn wait_self_test(child: &mut std::process::Child, cancel: &AtomicBool) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(40);
    let result = (|| {
        while Instant::now() < deadline {
            active(cancel)?;
            if let Some(status) = child.try_wait()? {
                ensure!(status.success(), "新版自检失败");
                return Ok(());
            }
            thread::sleep(Duration::from_millis(50));
        }
        anyhow::bail!("新版自检超时")
    })();
    if result.is_err() {
        let _ = child.kill();
        let _ = child.wait();
    }
    result
}

#[derive(Debug)]
pub(super) struct IncompleteRollback;

impl std::fmt::Display for IncompleteRollback {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("回退未完成，请从安装目录的 .Roxi-rollback- 文件夹恢复原文件")
    }
}
impl std::error::Error for IncompleteRollback {}

/// Rename only known package files. Keep the user profile and any extra files
/// outside the transaction. The launcher is removed first and published last.
pub(crate) fn replace(
    staged: &Path,
    dest: &Path,
    finalize: impl FnOnce() -> Result<()>,
) -> Result<()> {
    let _guards = [
        pin(dest, true)?,
        pin(staged, true)?,
        pin(&staged.join("runtime"), true)?,
    ];
    ensure!(
        exists(staged, true)?
            && exists(&staged.join("runtime"), true)?
            && exists(dest, true)?
            && staged.canonicalize()? != dest.canonicalize()?,
        "安装目录无效"
    );
    let runtime = dest.join("runtime");
    let had_runtime = exists(&runtime, true)?;
    let backup = tempfile::Builder::new()
        .prefix(".Roxi-rollback-")
        .tempdir_in(dest)?;
    fs::create_dir(backup.path().join("runtime"))?;
    let backup_guards = [
        pin(backup.path(), true)?,
        pin(&backup.path().join("runtime"), true)?,
    ];
    for file in FILES {
        ensure!(exists(&staged.join(file), false)?, "安装文件不完整");
        exists(&dest.join(file), false)?;
    }
    if !had_runtime {
        fs::create_dir(&runtime)?;
    }
    let runtime_guard = pin(&runtime, true)?;
    let mut original = Vec::new();
    let mut published = Vec::new();
    let commit = (|| {
        let mut previous = Vec::new();
        for &file in FILES {
            let src = dest.join(file);
            if exists(&src, false)? {
                let copy = backup.path().join(file);
                fs::rename(src, &copy)?;
                original.push(file);
                previous.push(pin(&copy, false)?);
            }
        }
        for &file in FILES.iter().rev() {
            fs::rename(staged.join(file), dest.join(file))?;
            published.push(file);
        }
        let _final_files = pin_payload(dest)?;
        finalize()
    })();
    if let Err(e) = commit {
        let mut restored = true;
        for file in published.into_iter().rev() {
            if !original.contains(&file) && fs::remove_file(dest.join(file)).is_err() {
                restored = false;
            }
        }
        for file in original.into_iter().rev() {
            if fs::rename(backup.path().join(file), dest.join(file)).is_err() {
                restored = false;
            }
        }
        if !had_runtime {
            drop(runtime_guard);
            let _ = fs::remove_dir(runtime);
        }
        if !restored {
            drop(backup_guards);
            let _saved = backup.keep();
            return Err(IncompleteRollback.into());
        }
        return Err(e).context("安装失败，已恢复原文件");
    }
    Ok(())
}
