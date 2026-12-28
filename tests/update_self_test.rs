//! Exercise the command used by both the staging and post-install checks.
use anyhow::{Result, ensure};
use std::{
    os::windows::process::CommandExt,
    path::Path,
    process::Command,
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::HWND,
    System::Threading::CREATE_NO_WINDOW,
    UI::WindowsAndMessaging::{EnumWindows, GetWindowThreadProcessId, IsWindowVisible},
};

unsafe extern "system" fn no_visible_window(window: HWND, pid: isize) -> i32 {
    let mut owner = 0;
    // SAFETY: EnumWindows supplies the HWND and owner is a writable DWORD.
    unsafe {
        GetWindowThreadProcessId(window, &mut owner);
        (owner != pid as u32 || IsWindowVisible(window) == 0).into()
    }
}

fn silent_check(exe: &Path) -> Result<bool> {
    let scratch = tempfile::tempdir()?;
    let mut child = Command::new(exe)
        .arg("--self-test")
        .env("LOCALAPPDATA", scratch.path())
        .env("TMP", scratch.path())
        .env("TEMP", scratch.path())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()?;
    let deadline = Instant::now() + Duration::from_secs(25);
    while child.try_wait()?.is_none() {
        // SAFETY: the callback borrows no data, only the child process ID.
        let silent = unsafe { EnumWindows(Some(no_visible_window), child.id() as isize) != 0 };
        if !silent || Instant::now() >= deadline {
            let _ = child.kill();
            child.wait()?;
            ensure!(silent, "update self-test opened a visible window");
            anyhow::bail!("update self-test timed out");
        }
        thread::sleep(Duration::from_millis(10));
    }
    Ok(child.wait()?.success())
}

#[test]
#[ignore = "Uses the prepared runtime and isolated loopback listeners"]
fn update_checks_are_silent_and_still_reject_a_missing_runtime() -> Result<()> {
    let exe = Path::new(env!("CARGO_BIN_EXE_Roxi"));
    assert!(silent_check(exe)?);
    let staged = tempfile::tempdir()?;
    let copy = staged.path().join("Roxi.exe");
    // An empty runtime also prevents the developer build's fallback to the repo.
    let runtime = staged.path().join("runtime");
    std::fs::create_dir(&runtime)?;
    std::fs::copy(exe, &copy)?;
    assert!(!silent_check(&copy)?);
    // A 1.0.5 updater will only extract these seven rule files. The eighth
    // provider must work from the new executable even on a clean install.
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("runtime");
    for name in [
        "mihomo.exe",
        "wintun.dll",
        "cn-domain.mrs",
        "microsoft-cn.mrs",
        "apple-cn.mrs",
        "gfw.mrs",
        "openai.mrs",
        "github.mrs",
        "cn-ip.mrs",
    ] {
        std::fs::copy(source.join(name), runtime.join(name))?;
    }
    assert!(silent_check(&copy)?);
    Ok(())
}
