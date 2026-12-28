use super::*;
use std::{
    fs,
    io::{Cursor, Write},
    path::Path,
};
use zip::{ZipWriter, write::SimpleFileOptions};

const TEST_VERSION: &str = "1.2.3";

#[test]
#[ignore = "Requires a known previous archive and a signed candidate in dist. Uses only temporary installs."]
fn packaged_upgrade_and_failed_commit_preserve_previous_install() -> Result<()> {
    use sha2::{Digest, Sha256};
    if std::env::var_os("ROXI_TEST_UPGRADE").is_none() {
        return Ok(());
    }
    let previous = env::var("ROXI_PREVIOUS_VERSION")?;
    let digest = env::var("ROXI_PREVIOUS_SHA256")?;
    let version = env!("CARGO_PKG_VERSION");
    ensure!(release::newer_stable(version, &previous)?, "旧版本号无效");
    let zip = |v: &str| format!("dist/Roxi-{v}-windows-x64.zip");
    let old = fs::read(zip(&previous))?;
    ensure!(
        format!("{:x}", Sha256::digest(&old)).eq_ignore_ascii_case(&digest),
        "旧版校验不符"
    );
    let current = fs::read(zip(version))?;
    signature::verify(
        version,
        current.len() as u64,
        &format!("{:x}", Sha256::digest(&current)),
        &fs::read(format!("{}.sig", zip(version)))?,
    )?;
    let dest = tempfile::tempdir()?;
    let before = extract(Cursor::new(old), &previous, dest.path())?;
    let installed = dest.path().join("Roxi.exe");
    self_test(dest.path(), &before)?;
    assert_eq!(product_version(&installed)?, release::numbers(&previous)?);
    let marker = dest.path().join("preserve.test");
    fs::write(&marker, b"not part of release")?;
    for fail in [true, false] {
        let stage = tempfile::tempdir()?;
        let after = extract(Cursor::new(&current), version, stage.path())?;
        self_test(stage.path(), &after)?;
        let mut finalized = false;
        let attempt = replace(stage.path(), dest.path(), || {
            self_test(dest.path(), &after)?;
            finalized = true;
            ensure!(!fail, "模拟提交失败");
            Ok(())
        });
        assert!(finalized, "{attempt:?}");
        if fail {
            assert!(attempt.is_err());
        } else {
            attempt?;
        }
        let (expected, revision) = if fail {
            (&before, previous.as_str())
        } else {
            (&after, version)
        };
        assert_eq!(product_version(&installed)?, release::numbers(revision)?);
        assert_eq!(&handoff::manifest(dest.path())?, expected);
        assert_eq!(fs::read(&marker)?, b"not part of release");
        self_test(dest.path(), expected)?;
    }
    Ok(())
}

fn fixture(first: &str, count: usize) -> Cursor<Vec<u8>> {
    let mut z = ZipWriter::new(Cursor::new(vec![]));
    for (i, name) in FILES.iter().take(count).enumerate() {
        let file = if i == 0 { first } else { *name };
        z.start_file(
            format!("Roxi-{TEST_VERSION}-windows-x64/{file}"),
            SimpleFileOptions::default(),
        )
        .unwrap();
        z.write_all(file.as_bytes()).unwrap();
    }
    z.finish().unwrap()
}

#[test]
fn exact_manifest_and_only_plain_files() -> Result<()> {
    let scratch = tempfile::tempdir()?;
    let hash = extract(
        fixture("Roxi.exe", FILES.len()),
        TEST_VERSION,
        scratch.path(),
    )?;
    assert_eq!(hash, handoff::manifest(scratch.path())?);
    for file in FILES {
        assert_eq!(fs::read(scratch.path().join(file))?, file.as_bytes());
    }
    assert!(
        extract(
            fixture("Roxi.exe", FILES.len()),
            TEST_VERSION,
            scratch.path()
        )
        .is_err()
    );
    Ok(())
}

#[test]
fn reject_traversal_extra_architectures_partial_or_injected_release() -> Result<()> {
    for name in [
        "../evil.exe",
        r"..\evil.exe",
        "runtime/../Roxi.exe",
        "roxi.exe",
        "Roxi.exe:name",
        "C:/Roxi.exe",
        "unknown.txt",
        "Roxi.exe/",
    ] {
        let scratch = tempfile::tempdir()?;
        let destination = scratch.path().join("stage");
        fs::create_dir(&destination)?;
        assert!(
            extract(fixture(name, FILES.len()), TEST_VERSION, &destination).is_err(),
            "{name}"
        );
        assert!(!scratch.path().join("evil.exe").exists());
    }
    let dir = tempfile::tempdir()?;
    assert!(extract(fixture("Roxi.exe", FILES.len()), "1.2.4", dir.path()).is_err());
    assert!(
        extract(
            fixture("Roxi.exe", FILES.len() - 1),
            TEST_VERSION,
            dir.path()
        )
        .is_err()
    );
    Ok(())
}

fn install_tree(dir: &Path, bytes: &[u8]) -> Result<()> {
    fs::create_dir(dir.join("runtime"))?;
    for file in FILES {
        fs::write(dir.join(file), bytes)?;
    }
    Ok(())
}

#[test]
fn upgrade_rolls_back_all_files_when_commit_fails() -> Result<()> {
    let old = tempfile::tempdir()?;
    let stage = tempfile::tempdir()?;
    install_tree(old.path(), b"old")?;
    install_tree(stage.path(), b"new")?;
    fs::write(old.path().join("user.txt"), b"keep")?;
    let mut changed = false;
    let result = replace(stage.path(), old.path(), || {
        assert_eq!(fs::read(old.path().join("Roxi.exe"))?, b"new");
        changed = true;
        anyhow::bail!("reject version")
    });
    assert!(result.is_err() && changed);
    for file in FILES {
        assert_eq!(fs::read(old.path().join(file))?, b"old");
    }
    assert_eq!(fs::read(old.path().join("user.txt"))?, b"keep");
    Ok(())
}

#[test]
fn clean_install_and_partial_rollback() -> Result<()> {
    use std::os::windows::fs::OpenOptionsExt;
    let old = tempfile::tempdir()?;
    let stage = tempfile::tempdir()?;
    install_tree(stage.path(), b"first")?;
    replace(stage.path(), old.path(), || Ok(()))?;
    let next = tempfile::tempdir()?;
    install_tree(next.path(), b"second")?;
    let lock = fs::File::options()
        .read(true)
        .share_mode(0)
        .open(old.path().join(FILES[6]))?;
    assert!(
        replace(next.path(), old.path(), || panic!(
            "commit despite locked runtime"
        ))
        .is_err()
    );
    drop(lock);
    for file in FILES {
        assert_eq!(fs::read(old.path().join(file))?, b"first");
    }
    Ok(())
}

fn api_response() -> serde_json::Value {
    serde_json::json!({
       "draft": false, "prerelease": false, "tag_name":"v1.2.3",
       "assets":[
          {"name":"Roxi-1.2.3-windows-x64.zip", "state":"uploaded", "size":100,
           "digest":format!("sha256:{}", "a".repeat(64)),
           "browser_download_url":"https://github.com/Zsnd/Roxi/releases/download/v1.2.3/Roxi-1.2.3-windows-x64.zip"},
          {"name":"Roxi-1.2.3-windows-x64.zip.sha256","state":"uploaded","size":97,
           "browser_download_url":"https://github.com/Zsnd/Roxi/releases/download/v1.2.3/Roxi-1.2.3-windows-x64.zip.sha256"},
          {"name":"Roxi-1.2.3-windows-x64.zip.sig","state":"uploaded","size":170,
           "browser_download_url":"https://github.com/Zsnd/Roxi/releases/download/v1.2.3/Roxi-1.2.3-windows-x64.zip.sig"}
       ]
    })
}

#[test]
fn stable_releases_require_exact_publisher_platform_and_signature() -> Result<()> {
    let valid = api_response();
    assert_eq!(
        release::parse(&valid, "1.1.9")?.unwrap().version,
        TEST_VERSION
    );
    assert!(release::parse(&valid, "1.2.3")?.is_none());
    assert!(release::parse(&valid, "1.2.10")?.is_none());
    for field in ["draft", "prerelease"] {
        let mut item = valid.clone();
        item[field] = true.into();
        assert!(release::parse(&item, "1.1.0")?.is_none());
    }
    for tag in [
        "v2.0",
        "v2.1.0-rc1",
        "v3.0.0/../evil",
        "v9.1.000",
        "2.1.0+meta",
    ] {
        let mut item = valid.clone();
        item["tag_name"] = tag.into();
        assert!(release::parse(&item, "1.1.0").is_err());
    }
    for (field, value) in [
        ("state", "pending".into()),
        ("name", "Roxi-1.2.3-windows-arm64.zip".into()),
        ("size", (500 << 20).into()),
        (
            "browser_download_url",
            "https://malicious.example/Roxi.zip".into(),
        ),
        ("digest", "sha256:invalid".into()),
    ] {
        let mut item = valid.clone();
        item["assets"][0][field] = value;
        assert!(release::parse(&item, "1.1.0").is_err(), "{field}");
    }
    let mut incomplete = valid.clone();
    incomplete["assets"].as_array_mut().unwrap().pop();
    assert!(release::parse(&incomplete, "1.1.0").is_err());
    Ok(())
}

#[test]
fn checksum_records_are_bound_to_archive_and_api_digest() -> Result<()> {
    let release = release::parse(&api_response(), "1.1.0")?.unwrap();
    let hash = "A".repeat(64);
    let file = "Roxi-1.2.3-windows-x64.zip";
    let ok = format!("{hash}  {file}\r\n");
    assert_eq!(release.checksum(ok.as_bytes())?, "a".repeat(64));
    for value in [
        format!("{hash}  other.zip"),
        format!("{ok}{ok}"),
        "bad".into(),
        format!("{}  {file}", "b".repeat(64)),
    ] {
        assert!(release.checksum(value.as_bytes()).is_err());
    }
    Ok(())
}

#[test]
fn stale_or_forged_worker_paths_are_invalid() {
    assert!(handoff::valid_name(
        ".Roxi-upgrade-012345678901234567890123"
    ));
    for name in [
        ".Roxi-upgrade-",
        ".Roxi-upgrade-../../hijack",
        r"C:\Roxi",
        r".Roxi-upgrade-0123456789012345678901\2",
        "Roxi.exe",
    ] {
        assert!(!handoff::valid_name(name));
    }
}

#[test]
fn staged_files_bound_to_the_download_and_relaunch_cleans_only_our_files() -> Result<()> {
    let root = tempfile::tempdir()?;
    let dir = root.path().join(".Roxi-upgrade-012345678901234567890123");
    let stage = dir.join("next");
    fs::create_dir_all(&stage)?;
    install_tree(&stage, b"signed")?;
    let before = handoff::manifest(&stage)?;
    fs::write(stage.join("runtime/wintun.dll"), b"edited")?;
    assert_ne!(before, handoff::manifest(&stage)?);
    fs::write(stage.join("keep.txt"), b"keep")?;
    let helper = dir.join("Roxi.update.exe");
    fs::write(&helper, b"stub")?;
    fs::write(dir.join("ready"), b"")?;
    handoff::cleanup(&dir)?;
    assert!(!helper.exists());
    assert!(!stage.join("Roxi.exe").exists());
    assert_eq!(fs::read(stage.join("keep.txt"))?, b"keep");
    Ok(())
}

#[test]
fn final_checks_lock_runtime_and_launcher() -> Result<()> {
    let old = tempfile::tempdir()?;
    let next = tempfile::tempdir()?;
    install_tree(old.path(), b"prev")?;
    install_tree(next.path(), b"new")?;
    replace(next.path(), old.path(), || {
        for rel in ["Roxi.exe", "runtime/wintun.dll"] {
            assert!(fs::write(old.path().join(rel), b"unverified").is_err());
        }
        assert!(fs::rename(old.path().join("runtime"), old.path().join("swapped")).is_err());
        Ok(())
    })?;
    assert_eq!(fs::read(old.path().join("Roxi.exe"))?, b"new");
    Ok(())
}

#[test]
fn binary_reports_the_published_version() -> Result<()> {
    assert_eq!(
        product_version(&env::current_exe()?)?,
        release::numbers(concat!(
            env!("CARGO_PKG_VERSION_MAJOR"),
            ".",
            env!("CARGO_PKG_VERSION_MINOR"),
            ".",
            env!("CARGO_PKG_VERSION_PATCH")
        ))?
    );
    Ok(())
}

#[test]
fn downloaded_bytes_and_length_must_match_before_unpacking() -> Result<()> {
    let release = release::parse(&api_response(), "1.0.0")?.unwrap();
    use sha2::{Digest, Sha256};
    let bytes = [b'A'; 100];
    let expected = format!("{:x}", Sha256::digest(bytes));
    let mut copied = release.verify(&bytes[..], tempfile::tempfile()?, &expected)?;
    let mut content = Vec::new();
    std::io::Read::read_to_end(&mut copied, &mut content)?;
    assert_eq!(content, bytes);
    for n in [99, 100, 101, 1_000_000] {
        assert!(
            release
                .verify(Cursor::new(vec![b'B'; n]), tempfile::tempfile()?, &expected)
                .is_err()
        );
    }
    Ok(())
}

#[test]
fn cancelling_a_stalled_download_never_waits_for_the_network() {
    use std::{
        sync::mpsc,
        thread,
        time::{Duration, Instant},
    };
    let cancel = AtomicBool::new(false);
    let (_sender, receiver) = mpsc::channel();
    let start = Instant::now();
    thread::scope(|scope| {
        scope.spawn(|| {
            thread::sleep(Duration::from_millis(40));
            cancel.store(true, Ordering::Release);
        });
        assert!(receive_archive(receiver, &cancel).is_err());
    });
    assert!(start.elapsed() < Duration::from_secs(2));
}

#[test]
fn cancelled_extraction_cleans_partial_payload() -> Result<()> {
    use std::io::{Read, Seek};
    struct Interrupt<'a> {
        bytes: Cursor<Vec<u8>>,
        cancel: &'a AtomicBool,
        root: &'a Path,
    }
    impl Seek for Interrupt<'_> {
        fn seek(&mut self, pos: io::SeekFrom) -> io::Result<u64> {
            self.bytes.seek(pos)
        }
    }
    impl Read for Interrupt<'_> {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            if fs::read_dir(self.root)?
                .flatten()
                .any(|e| e.path().join("next/Roxi.exe").is_file())
            {
                self.cancel.store(true, Ordering::Release);
            }
            self.bytes.read(buf)
        }
    }
    let root = tempfile::tempdir()?;
    let cancel = AtomicBool::new(false);
    let source = Interrupt {
        bytes: fixture("Roxi.exe", FILES.len()),
        cancel: &cancel,
        root: root.path(),
    };
    let error = stage(&root.path().join("Roxi.exe"), source, TEST_VERSION, &cancel)
        .err()
        .unwrap();
    assert!(cancel.load(Ordering::Acquire));
    assert!(format!("{error:#}").contains("取消"));
    assert!(fs::read_dir(root.path())?.next().is_none());
    Ok(())
}

#[test]
fn cancellation_reaps_a_running_self_test() -> Result<()> {
    use std::{
        os::windows::process::CommandExt,
        process::Command,
        thread,
        time::{Duration, Instant},
    };
    const MARKER: &str = "ROXI_TEST_SLEEP_CHILD";
    if env::var_os(MARKER).is_some() {
        thread::sleep(Duration::from_secs(15));
        return Ok(());
    }
    let mut child = Command::new(env::current_exe()?)
        .args([
            "--exact",
            "update::tests::cancellation_reaps_a_running_self_test",
        ])
        .env(MARKER, "1")
        .creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW)
        .spawn()?;
    let start = Instant::now();
    assert!(package::wait_self_test(&mut child, &AtomicBool::new(true)).is_err());
    assert!(child.try_wait()?.is_some());
    assert!(start.elapsed() < Duration::from_secs(2));
    Ok(())
}

#[test]
fn allow_equal_numbered_stable_upgrade_only_from_a_prerelease() -> Result<()> {
    assert!(release::parse(&api_response(), "1.2.3-rc.1")?.is_some());
    assert!(release::parse(&api_response(), "1.2.3")?.is_none());
    assert!(release::parse(&api_response(), "1.2.4-rc.1")?.is_none());
    Ok(())
}
