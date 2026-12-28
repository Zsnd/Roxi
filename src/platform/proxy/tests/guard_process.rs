//! Launch the test binary as both owner and helper. Only a temporary mock
//! proxy is touched. No WinINet access, listeners or system settings.
use super::*;
use crate::platform::proxy_guard::watch;
use std::{
    env,
    os::windows::process::CommandExt,
    process::{self, Command},
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

const TEST: &str = "platform::proxy::tests::guard_process::fixture";
const ABNORMAL_EXIT: i32 = 27;

fn command(dir: &Path, role: &str) -> Result<Command> {
    let mut child = Command::new(env::current_exe()?);
    child
        .args(["--ignored", "--exact", TEST])
        .creation_flags(CREATE_NO_WINDOW)
        .env("ROXI_GUARD_TEST_DIR", dir)
        .env("ROXI_GUARD_TEST_ROLE", role);
    Ok(child)
}

fn previous() -> Proxy {
    Proxy {
        flags: PROXY_TYPE_DIRECT | PROXY_TYPE_AUTO_PROXY_URL | PROXY_TYPE_PROXY,
        server: "proxy.example:8000".into(),
        bypass: "intranet.example;<local>".into(),
        script: "https://example.invalid/test.pac".into(),
    }
}

#[test]
#[ignore = "Subprocess entry only, invoked from proxy_guard_process_lifecycle"]
fn fixture() -> Result<()> {
    let Some(dir) = env::var_os("ROXI_GUARD_TEST_DIR") else {
        return Ok(());
    };
    let dir = Path::new(&dir);
    ensure!(
        dir.parent() == Some(env::temp_dir().as_path())
            && dir
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("roxi-guard-test-"),
        "测试路径无效"
    );
    let role = env::var("ROXI_GUARD_TEST_ROLE")?;
    let mock = dir.join("proxy.json");
    if role == "helper" {
        let result = watch(dir, |snapshot| {
            let mut os = Mock {
                value: serde_json::from_slice(&fs::read(&mock)?)?,
                writes: 0,
                fail_once: false,
            };
            restore_login_with(&mut os, snapshot)?;
            fs::write(&mock, serde_json::to_vec(&os.value)?)?;
            Ok(())
        });
        crate::platform::atomic_write(&dir.join("finished"), &[u8::from(result.is_ok())])?;
        return result;
    }

    let lock = fs::File::create_new(dir.join("instance.lock"))?;
    lock.try_lock()?;
    let mut os = Mock {
        value: previous(),
        writes: 0,
        fail_once: false,
    };
    let (state, mut guard) = acquire(&mut os, dir, 7890, Start(true), |state| {
        ProxyGuard::launch(dir, state, &mut command(dir, "helper")?)
    })?;
    ensure!(guard.alive(), "恢复进程未就绪");
    match role.as_str() {
        "clean" => {
            state.release_with(&mut os, dir, || assert!(guard.alive()))?;
            assert!(guard.alive());
            guard.stop()?;
            assert!(!guard.alive());
            assert_eq!(os.value, previous());
            return Ok(());
        }
        "restored" => os.value = previous(),
        "foreign" => os.value = Proxy::local(9000),
        "changed" => os.value.bypass.push_str(";new"),
        "replaced" => persist(dir, &Session::Proxy(state))?,
        "crash" => {}
        _ => bail!("测试参数无效"),
    }
    fs::write(mock, serde_json::to_vec(&os.value)?)?;
    // No Drop handlers: simulate a GUI terminated while the proxy is active.
    process::exit(ABNORMAL_EXIT);
}

#[test]
fn proxy_guard_process_lifecycle() -> Result<()> {
    for role in [
        "clean", "crash", "restored", "foreign", "changed", "replaced",
    ] {
        let temp = tempfile::Builder::new()
            .prefix("roxi-guard-test-")
            .tempdir()?;
        let dir = temp.path();
        let result = command(dir, role)?.output()?;
        let clean = role == "clean";
        assert_eq!(
            result.status.code(),
            Some(if clean { 0 } else { ABNORMAL_EXIT }),
            "{role}: {}",
            String::from_utf8_lossy(&result.stdout)
        );
        let deadline = Instant::now() + Duration::from_secs(6);
        while !dir.join("finished").is_file() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(30));
        }
        let restored = matches!(role, "clean" | "crash" | "restored");
        assert_eq!(
            fs::read(dir.join("finished"))?,
            [u8::from(restored)],
            "{role}"
        );
        assert_eq!(recovery_pending(dir), !restored);
        if !clean {
            let proxy: Proxy = serde_json::from_slice(&fs::read(dir.join("proxy.json"))?)?;
            let mut expected = if restored {
                previous()
            } else if role == "foreign" {
                Proxy::local(9000)
            } else {
                Proxy::local(7890)
            };
            if role == "changed" {
                expected.bypass.push_str(";new");
            }
            assert_eq!(proxy, expected, "{role}");
        }
    }
    Ok(())
}
