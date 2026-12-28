//! Application updates are explicit and independent of the daily rules task.
use anyhow::{Context, Result, ensure};
use std::{
    env, fs, io,
    path::Path,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::Duration,
};
use tempfile::TempDir;

mod handoff;
mod package;
mod release;
mod signature;
pub(crate) use package::{FILES, exists, extract, pin, replace, self_test};

pub(crate) struct Prepared {
    dir: TempDir,
    version: String,
    manifest: String,
}

pub(crate) fn check(proxy: Option<u16>) -> Result<Option<String>> {
    Ok(release::latest(proxy)?.1.map(|r| r.version))
}

fn active(cancel: &AtomicBool) -> Result<()> {
    ensure!(!cancel.load(Ordering::Acquire), "已取消更新");
    Ok(())
}

fn download(version: &str, proxy: Option<u16>) -> Result<fs::File> {
    let (client, latest) = release::latest(proxy)?;
    // Re-read /latest at confirmation so a deleted or superseded release
    // cannot silently install a different version.
    let update = latest
        .filter(|r| r.version == version)
        .context("发行版本已变更，请重新检查")?;
    // On Windows tempfile opens the file exclusively with DELETE_ON_CLOSE.
    // Even a stalled request terminated at process exit leaves no named stage.
    update
        .download(&client, tempfile::tempfile()?)
        .context("获取或校验新版失败")
}

fn receive_archive(
    receiver: mpsc::Receiver<Result<fs::File>>,
    cancel: &AtomicBool,
) -> Result<fs::File> {
    loop {
        active(cancel)?;
        match receiver.recv_timeout(Duration::from_millis(50)) {
            Ok(result) => return result,
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => anyhow::bail!("下载线程异常退出"),
        }
    }
}

pub(crate) fn prepare(version: &str, proxy: Option<u16>, cancel: &AtomicBool) -> Result<Prepared> {
    ensure!(!crate::platform::is_admin(), "请以普通权限打开 Roxi 后更新");
    active(cancel)?;
    let exe = env::current_exe()?;
    let root = exe.parent().context("找不到应用目录")?;
    ensure!(
        exe.file_name()
            .is_some_and(|n| n.eq_ignore_ascii_case("Roxi.exe"))
            && exists(&root.join("runtime"), true)?,
        "请在完整的 Roxi 安装目录中更新"
    );
    let (sender, receiver) = mpsc::channel();
    let requested = version.to_owned();
    // The network thread never owns an extracted directory or a child.
    // The caller can therefore join the staging thread without waiting for
    // a blocking TLS request or a long HTTP timeout.
    thread::Builder::new()
        .name("roxi-download".into())
        .spawn(move || {
            let _ = sender.send(download(&requested, proxy));
        })?;
    let archive = receive_archive(receiver, cancel)?;
    stage(&exe, archive, version, cancel)
}

fn stage(
    exe: &Path,
    archive: impl io::Read + io::Seek,
    version: &str,
    cancel: &AtomicBool,
) -> Result<Prepared> {
    active(cancel)?;
    let root = exe.parent().context("找不到应用目录")?;
    let dir = tempfile::Builder::new()
        .prefix(handoff::PREFIX)
        .rand_bytes(24)
        .tempdir_in(root)
        .context("安装目录不可写")?;
    let _guard = pin(dir.path(), true)?;
    let next = dir.path().join("next");
    fs::create_dir(&next)?;
    let manifest = package::unpack(archive, version, &next, cancel).context("新版解包失败")?;
    active(cancel)?;
    let candidate = next.join("Roxi.exe");
    let _exe = pin(&candidate, false)?;
    ensure!(
        product_version(&candidate)? == release::numbers(version)?,
        "程序与发布版本不一致"
    );
    package::test_staged(&next, &manifest, cancel).context("新版自检失败")?;
    active(cancel)?;
    let mut helper = fs::File::create_new(dir.path().join(handoff::HELPER))?;
    io::copy(&mut fs::File::open(exe)?, &mut helper)?;
    active(cancel)?;
    Ok(Prepared {
        dir,
        version: version.to_owned(),
        manifest,
    })
}

fn product_version(exe: &Path) -> Result<[u16; 3]> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{
        GetFileVersionInfoSizeW, GetFileVersionInfoW, VS_FIXEDFILEINFO, VerQueryValueW,
    };
    let path: Vec<_> = exe.as_os_str().encode_wide().chain([0]).collect();
    let mut ptr = std::ptr::null_mut();
    let mut size = 0;
    // SAFETY: the root VS_FIXEDFILEINFO returned by VerQueryValueW is read
    // while its backing buffer is alive. The native path is NUL-terminated.
    unsafe {
        let len = GetFileVersionInfoSizeW(path.as_ptr(), std::ptr::null_mut());
        ensure!((1..=1 << 20).contains(&len), "程序版本信息无效");
        let mut data = vec![0u8; len as usize];
        if GetFileVersionInfoW(path.as_ptr(), 0, len, data.as_mut_ptr().cast()) == 0 {
            return Err(io::Error::last_os_error().into());
        }
        ensure!(
            VerQueryValueW(
                data.as_ptr().cast(),
                windows_sys::w!("\\"),
                &mut ptr,
                &mut size
            ) != 0
                && !ptr.is_null()
                && (size as usize) >= size_of::<VS_FIXEDFILEINFO>(),
            "缺少程序版本"
        );
        let fixed = ptr.cast::<VS_FIXEDFILEINFO>().read_unaligned();
        let (hi, lo) = (fixed.dwProductVersionMS, fixed.dwProductVersionLS);
        Ok([(hi >> 16) as u16, hi as u16, (lo >> 16) as u16])
    }
}

pub(crate) use handoff::{handle_helper, parent_pid};
#[cfg(test)]
mod tests;
