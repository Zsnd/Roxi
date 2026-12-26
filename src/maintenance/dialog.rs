use super::Kind;
use anyhow::{Context, Result, ensure};
use std::{ffi::OsString, os::windows::ffi::OsStringExt, path::PathBuf};
use windows_sys::Win32::{
    Foundation::SYSTEMTIME,
    System::SystemInformation::GetLocalTime,
    UI::{Controls::Dialogs::*, Input::KeyboardAndMouse::GetActiveWindow},
};

/// Use native, owned dialogs and never change the process working directory.
/// The resulting path is independently validated before reading or writing.
pub(super) fn select(kind: Kind, save: bool) -> Result<Option<PathBuf>> {
    let mut buffer = vec![0u16; 32_768];
    let (title, name, filter) = match kind {
        Kind::Diagnostic => ("导出诊断", "诊断", "诊断文本 (*.txt)\0*.txt\0\0"),
        Kind::Backup => (
            if save {
                "备份配置 · 仅限本机当前 Windows 账户恢复"
            } else {
                "恢复配置"
            },
            "配置",
            "Roxi 加密备份 (*.roxi)\0*.roxi\0\0",
        ),
    };
    let title: Vec<_> = title.encode_utf16().chain(Some(0)).collect();
    let filter: Vec<_> = filter.encode_utf16().collect();
    if save {
        let mut t = SYSTEMTIME::default();
        // SAFETY: t is a valid output buffer.
        unsafe { GetLocalTime(&mut t) };
        let default_name = format!(
            "Roxi-{name}-{:04}{:02}{:02}-{:02}{:02}{:02}.{}",
            t.wYear,
            t.wMonth,
            t.wDay,
            t.wHour,
            t.wMinute,
            t.wSecond,
            kind.extension()
        );
        for (slot, code) in buffer.iter_mut().zip(default_name.encode_utf16()) {
            *slot = code;
        }
    }
    // SAFETY: title, filter, file buffer, and owner remain live for the
    // synchronous call. The dialog will not test-create the selected file.
    unsafe {
        let mut options = OPENFILENAMEW {
            lStructSize: size_of::<OPENFILENAMEW>() as u32,
            hwndOwner: GetActiveWindow(),
            lpstrTitle: title.as_ptr(),
            lpstrFilter: filter.as_ptr(),
            nFilterIndex: 1,
            lpstrFile: buffer.as_mut_ptr(),
            nMaxFile: buffer.len() as u32,
            Flags: OFN_EXPLORER
                | OFN_DONTADDTORECENT
                | OFN_HIDEREADONLY
                | OFN_NODEREFERENCELINKS
                | OFN_NOCHANGEDIR
                | OFN_PATHMUSTEXIST
                | if save {
                    OFN_NOTESTFILECREATE
                } else {
                    OFN_FILEMUSTEXIST
                },
            ..Default::default()
        };
        let ok = if save {
            GetSaveFileNameW(&mut options)
        } else {
            GetOpenFileNameW(&mut options)
        };
        if ok == 0 {
            ensure!(CommDlgExtendedError() == 0, "无法打开文件选择窗口");
            return Ok(None);
        }
    }
    let end = buffer
        .iter()
        .position(|&c| c == 0)
        .context("文件路径过长")?;
    let mut path = PathBuf::from(OsString::from_wide(&buffer[..end]));
    if save && path.extension().is_none() {
        path.set_extension(kind.extension());
    }
    Ok(Some(path))
}
