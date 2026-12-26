//! Explicit repair only. Keep the exact old file and never replace a file
//! another writer installed after startup or during the final handoff.
use super::{FILE, Settings, decode_settings, encode_settings, platform, read_settings};
use anyhow::{Context, Result, ensure};
use std::{
    fs::File,
    io::{self, Write},
    mem::{offset_of, size_of, size_of_val},
    os::windows::{
        ffi::OsStrExt,
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawHandle,
    },
    path::Path,
};
use windows_sys::Win32::{
    Foundation::{ERROR_INVALID_DATA, ERROR_INVALID_PARAMETER},
    Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, DELETE, FILE_ATTRIBUTE_REPARSE_POINT,
        FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_GENERIC_READ,
        FILE_GENERIC_WRITE, FILE_RENAME_INFO, FILE_SHARE_READ, FILE_SHARE_WRITE, FileRenameInfo,
        GetFileInformationByHandle, SetFileInformationByHandle,
    },
};

fn exclusive(path: &Path, create: bool) -> io::Result<File> {
    File::options()
        .read(true)
        .write(true)
        .create_new(create)
        .access_mode(FILE_GENERIC_READ | FILE_GENERIC_WRITE | DELETE)
        .share_mode(0)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
}

// Renaming the open handle avoids an unlock/reopen race. Both names are
// generated internally and are simple siblings. ReplaceIfExists stays false.
fn rename_sibling(file: &File, target: &Path) -> io::Result<()> {
    let name: Vec<_> = target.as_os_str().encode_wide().collect();
    let offset = offset_of!(FILE_RENAME_INFO, FileName);
    let bytes = size_of_val(name.as_slice());
    if name.len() > 32767 {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let length = (offset + bytes + 2).div_ceil(size_of::<FILE_RENAME_INFO>());
    let mut buffer = vec![FILE_RENAME_INFO::default(); length];
    buffer[0].FileNameLength = bytes as u32;
    let buffer_size = size_of_val(buffer.as_slice()) as u32;
    let ptr = buffer.as_mut_ptr().cast::<u8>();
    // SAFETY: the aligned, zeroed buffer has room for the variable-length
    // UTF-16 tail. The file handle and buffer remain live for the entire call.
    let ok = unsafe {
        ptr.add(offset)
            .copy_from_nonoverlapping(name.as_ptr().cast(), bytes);
        SetFileInformationByHandle(
            file.as_raw_handle(),
            FileRenameInfo,
            ptr.cast(),
            buffer_size,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn archive_and_install(
    dir: &Path,
    old: &File,
    install: impl FnOnce() -> io::Result<()>,
) -> Result<()> {
    let backup = format!("settings-damaged-{}.dpapi", uuid::Uuid::new_v4().simple());
    rename_sibling(old, &dir.join(backup)).context("无法保留损坏的配置")?;
    if let Err(e) = install() {
        // A competing writer wins. Roll back only into a still-vacant name.
        rename_sibling(old, &dir.join(FILE))
            .context("恢复失败，原文件已保留为 settings-damaged-*.dpapi")?;
        return Err(e).context("恢复失败，原文件未变更");
    }
    Ok(())
}

pub fn restore_damaged(dir: &Path, settings: &Settings) -> Result<()> {
    // Confirm both the replacement and current Windows DPAPI session first.
    let cipher = encode_settings(settings)?;
    decode_settings(&platform::unprotect(&cipher)?)?;
    let dir = &std::path::absolute(dir)?;
    let directory = File::options()
        .read(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(dir)?;
    let meta = directory.metadata()?;
    ensure!(
        meta.is_dir() && meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0,
        "配置目录异常，已取消恢复"
    );

    let old = exclusive(&dir.join(FILE), false).context("无法独占原配置，请检查权限和占用情况")?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: old remains open and info is writable for this synchronous call.
    if unsafe { GetFileInformationByHandle(old.as_raw_handle(), &mut info) } == 0 {
        return Err(io::Error::last_os_error().into());
    }
    ensure!(info.nNumberOfLinks == 1, "配置文件有多个链接，已取消恢复");
    let meta = old.metadata()?;
    ensure!(
        meta.is_file() && meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0,
        "原配置不是普通文件"
    );
    // A larger file can never be loaded by this client. Archive it in place
    // without reading, truncating or relaxing the bounds on new settings.
    if meta.len() <= super::MAX_SETTINGS_BYTES as u64 {
        let bytes = read_settings(&old)?;
        match platform::unprotect(&bytes) {
            Ok(plain) => ensure!(
                decode_settings(&plain).is_err(),
                "当前配置可正常读取，请重新打开 Roxi"
            ),
            Err(e) => {
                // A temporary profile/permission failure is not evidence of corruption.
                let code = e
                    .downcast_ref::<io::Error>()
                    .and_then(io::Error::raw_os_error);
                if !code.is_some_and(|n| {
                    matches!(n as u32, ERROR_INVALID_DATA | ERROR_INVALID_PARAMETER)
                }) {
                    return Err(e);
                }
            }
        }
    }
    // Flush a complete sibling before changing either name. Drop the exclusive
    // handle before the TempPath guard removes the stage on any failure.
    let (file, mut path) = tempfile::Builder::new()
        .make_in(dir, |p| exclusive(p, true))?
        .into_parts();
    let mut staged = file;
    staged.write_all(&cipher)?;
    staged.sync_all()?;
    archive_and_install(dir, &old, || rename_sibling(&staged, &dir.join(FILE)))?;
    path.disable_cleanup(true);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn failed_install_rolls_back_without_clobbering_concurrent_settings() -> Result<()> {
        for concurrent in [false, true] {
            let temp = tempfile::tempdir()?;
            let dir = temp.path();
            let current = dir.join(FILE);
            fs::write(&current, b"original")?;
            let old = exclusive(&current, false)?;
            let staged = exclusive(&dir.join("staged"), true)?;
            let result = archive_and_install(dir, &old, || {
                if concurrent {
                    fs::write(&current, b"concurrent")?;
                    rename_sibling(&staged, &current)
                } else {
                    Err(io::ErrorKind::PermissionDenied.into())
                }
            });
            drop(old);
            drop(staged);
            assert!(result.is_err());
            if concurrent {
                assert_eq!(fs::read(&current)?, b"concurrent");
                let backup = fs::read_dir(dir)?
                    .filter_map(Result::ok)
                    .find(|entry| {
                        entry
                            .file_name()
                            .to_string_lossy()
                            .starts_with("settings-damaged-")
                    })
                    .context("missing preserved file")?;
                assert_eq!(fs::read(backup.path())?, b"original");
            } else {
                assert_eq!(fs::read(&current)?, b"original");
                assert_eq!(fs::read_dir(dir)?.count(), 2);
            }
        }
        Ok(())
    }
}
