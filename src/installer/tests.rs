use super::*;
use sha2::{Digest, Sha256};
use std::fs;

fn stage(temp: &Path, version: &str) -> Result<tempfile::TempDir> {
    let folder = tempfile::tempdir_in(temp)?;
    fs::create_dir(folder.path().join("runtime"))?;
    for file in update::FILES {
        fs::write(folder.path().join(file), version)?;
    }
    Ok(folder)
}

#[test]
fn clean_install_upgrade_rollback_uninstall_and_keep_profile() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let local = tmp.path();
    let root = local.join("Programs/Roxi");
    fs::create_dir(local.join("Programs"))?;
    fs::create_dir(local.join("Roxi"))?;
    let data = local.join("Roxi/settings.dpapi");
    fs::write(&data, "secret")?;
    deploy(stage(local, "1")?.path(), &root, false, || Ok(()))?;
    assert!(deploy(stage(local, "2")?.path(), &root, false, || Ok(())).is_err());
    assert!(
        deploy(stage(local, "2")?.path(), &root, true, || anyhow::bail!(
            "registration"
        ))
        .is_err()
    );
    for file in update::FILES {
        assert_eq!(fs::read(root.join(file))?, b"1");
    }
    deploy(stage(local, "2")?.path(), &root, true, || Ok(()))?;
    fs::write(root.join("user.txt"), "mine")?;
    assert!(remove_owned(&root, || anyhow::bail!("registry failure")).is_err());
    for file in update::FILES {
        assert_eq!(fs::read(root.join(file))?, b"2");
    }
    remove_owned(&root, || Ok(()))?;
    for file in update::FILES {
        assert!(!root.join(file).exists());
    }
    assert_eq!(fs::read(data)?, b"secret");
    assert_eq!(fs::read(root.join("user.txt"))?, b"mine");
    Ok(())
}

#[test]
fn migration_does_not_overwrite_or_remove_an_unrelated_shortcut() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let shortcut = tmp.path().join("Roxi.lnk");
    let exe = tmp.path().join("Roxi.exe");
    fs::write(&exe, "sample")?;
    let hash = desktop::create_link(&shortcut, &exe)?.unwrap();
    assert_eq!(desktop::create_link(&shortcut, &exe)?, None);
    assert!(desktop::owns_link(&shortcut, &hash)?);
    fs::write(&shortcut, "foreign")?;
    assert!(!desktop::owns_link(&shortcut, &hash)?);
    assert_eq!(desktop::create_link(&shortcut, &exe)?, None);
    assert_eq!(fs::read(&shortcut)?, b"foreign");
    Ok(())
}

#[test]
fn verify_footer_and_payload_before_extracting() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let exe = tmp.path().join("setup.exe");
    let mut bytes = b"MZ-stub".to_vec();
    let payload = b"mock archive";
    fs::write(&exe, &bytes)?;
    assert!(embedded(&exe)?.is_none());
    bytes.extend_from_slice(payload);
    bytes.extend_from_slice(&(payload.len() as u64).to_le_bytes());
    bytes.extend_from_slice(&Sha256::digest(&bytes));
    bytes.extend_from_slice(b"RoxiSetup1");
    fs::write(&exe, &bytes)?;
    assert_eq!(embedded(&exe)?.as_deref(), Some(payload.as_slice()));
    for i in [3, 7, bytes.len() - 18] {
        bytes[i] ^= 1;
        fs::write(&exe, &bytes)?;
        assert!(embedded(&exe).is_err());
        bytes[i] ^= 1;
    }
    Ok(())
}

#[test]
fn running_client_or_recovery_journal_blocks_maintenance() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    assert!(offline(root)?.is_empty());
    assert!(!root.join("Roxi").exists());
    for name in ["Roxi", "RouteX"] {
        let profile = root.join(name);
        fs::create_dir(&profile)?;
        let guard = fs::File::create(profile.join("instance.lock"))?;
        guard.try_lock()?;
        assert!(offline(root).is_err());
        drop(guard);
        let locks = offline(root)?;
        assert!(!locks.is_empty());
        assert!(offline(root).is_err());
        drop(locks);
        fs::write(profile.join("network-v1.dpapi"), "pending")?;
        assert!(offline(root).is_err());
        fs::remove_file(profile.join("network-v1.dpapi"))?;
    }
    Ok(())
}

#[test]
fn maintenance_locks_profiles_missing_an_instance_file_and_never_creates_a_profile() -> Result<()> {
    let local = tempfile::tempdir()?;
    let dir = local.path().join("Roxi");
    fs::create_dir(&dir)?;
    let held = offline(local.path())?;
    assert!(offline(local.path()).is_err());
    assert!(!matches!(
        crate::profile::open(local.path(), false, true),
        Ok(Some(_))
    ));
    assert!(!local.path().join("RouteX").exists());
    drop(held);
    assert!(!dir.join("instance.lock").exists());
    assert!(crate::profile::open(local.path(), false, true)?.is_some());
    Ok(())
}

#[test]
fn verified_migration_blocks_only_until_the_current_client_recovers() -> Result<()> {
    let local = tempfile::tempdir()?;
    let legacy = local.path().join("RouteX");
    fs::create_dir(&legacy)?;
    let journal = legacy.join("network-v1.dpapi");
    fs::write(&journal, "old session")?;
    let session = crate::profile::open(local.path(), false, true)?.unwrap();
    let active = session.dir.join("network-v1.dpapi");
    drop(session);
    assert!(offline(local.path()).is_err());
    assert_eq!(fs::read(&active)?, b"old session");
    fs::remove_file(active)?;
    drop(offline(local.path())?);
    fs::write(&journal, "unknown session")?;
    drop(crate::profile::open(local.path(), false, true)?);
    assert!(offline(local.path()).is_err());
    assert_eq!(fs::read(journal)?, b"unknown session");
    Ok(())
}

#[test]
fn purge_cannot_delete_a_new_or_unlocked_profile() -> Result<()> {
    let local = tempfile::tempdir()?;
    let old = local.path().join("RouteX");
    let new = local.path().join("Roxi");
    fs::create_dir(&old)?;
    fs::write(old.join("settings.dpapi"), "old")?;
    fs::write(old.join("instance.lock"), "")?;
    let held = offline(local.path())?;
    assert!(fs::remove_file(old.join("instance.lock")).is_err());
    fs::create_dir(&new)?;
    fs::write(new.join("settings.dpapi"), "new")?;
    let current = File::create(new.join("instance.lock"))?;
    current.try_lock()?;
    purge_locked(held)?;
    assert!(!old.exists());
    assert_eq!(fs::read(new.join("settings.dpapi"))?, b"new");
    assert!(new.join("instance.lock").exists());
    assert!(offline(local.path()).is_err());
    Ok(())
}

#[test]
fn explicit_data_cleanup_removes_only_known_state() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path().join("Roxi");
    fs::create_dir_all(dir.join("rules/v2"))?;
    for file in [
        "settings.dpapi",
        "traffic-v1.dpapi",
        "adaptive-v1.dpapi",
        "adaptive-pending-v1.dpapi",
        "rules/v2/active.json",
        "rules/v2/custom.mrs",
        "personal.txt",
    ] {
        fs::write(dir.join(file), "kept unless owned")?;
    }
    let owned = dir
        .join("rules/v2")
        .join(format!("{:x}.mrs", Sha256::digest(b"old")));
    let other = dir.join("rules/v2").join(format!("{}.mrs", "a".repeat(64)));
    fs::write(&owned, "old")?;
    fs::write(&other, "unrelated")?;
    purge_locked(offline(tmp.path())?)?;
    assert!(!dir.join("settings.dpapi").exists());
    assert!(!dir.join("traffic-v1.dpapi").exists());
    assert!(!dir.join("adaptive-v1.dpapi").exists());
    assert!(!dir.join("adaptive-pending-v1.dpapi").exists());
    assert!(!dir.join("rules/v2/active.json").exists());
    assert!(!owned.exists());
    assert!(other.exists());
    assert!(dir.join("personal.txt").exists());
    assert!(dir.join("rules/v2/custom.mrs").exists());
    Ok(())
}

#[test]
fn maintenance_lock_is_exclusive_and_not_persistent() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = installation(tmp.path())?;
    let first = maintenance_lock(&root)?;
    assert!(maintenance_lock(&root).is_err());
    drop(first);
    drop(maintenance_lock(&root)?);
    assert!(
        !root
            .parent()
            .unwrap()
            .join(".Roxi-maintenance.lock")
            .exists()
    );
    Ok(())
}

#[test]
fn only_remove_standard_startup_command_for_the_installed_copy() {
    use winreg::{enums::REG_EXPAND_SZ, types::ToRegValue};
    let root = Path::new(r"C:\Users\Example User\Programs\Roxi");
    let command = r#""C:\Users\Example User\Programs\Roxi\Roxi.exe" --startup"#;
    let mut value = command.to_reg_value();
    assert!(desktop::owns_startup(root, &value));
    assert!(!desktop::owns_startup(
        Path::new(r"C:\Portable\Roxi"),
        &value
    ));
    assert!(!desktop::owns_startup(
        root,
        &format!("{command} --custom").to_reg_value()
    ));
    value.vtype = REG_EXPAND_SZ;
    assert!(!desktop::owns_startup(root, &value));
}

#[test]
fn uninstall_supervisor_waits_and_removes_only_its_temporary_worker() -> Result<()> {
    let temp = tempfile::Builder::new()
        .prefix("Roxi-uninstall-")
        .tempdir()?;
    let helper = temp.path().join("Roxi.exe");
    // The copied test harness has no desktop entry point. The test runner only
    // executes the exact filter sent instead of the uninstaller's normal flag.
    fs::copy(env::current_exe()?, &helper)?;
    let script = include_str!("supervise.ps1").replace(
        "--remove-installed",
        "installer::tests::verify_footer_and_payload_before_extracting",
    );
    let status = Command::new(desktop::powershell()?)
        .current_dir(temp.path().parent().unwrap())
        .creation_flags(CREATE_NO_WINDOW)
        .env("ROXI_HELPER", &helper)
        .env("ROXI_PARENT", i32::MAX.to_string())
        .args([
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            &script,
        ])
        .status()?;
    assert!(status.success(), "supervisor failed: {status}");
    assert!(!temp.path().exists());
    Ok(())
}

#[test]
fn explicit_cleanup_handles_owned_recovery_archives_only() -> Result<()> {
    let local = tempfile::tempdir()?;
    for (dir, prefix, short) in [
        ("Roxi", "settings-damaged-", true),
        ("RouteX", "network-v1.migrated-", false),
    ] {
        let folder = local.path().join(dir);
        fs::create_dir(&folder)?;
        let id = uuid::Uuid::new_v4();
        let token = if short {
            id.simple().to_string()
        } else {
            id.to_string()
        };
        let file = folder.join(format!("{prefix}{token}.dpapi"));
        let other = folder.join(format!("{prefix}personal.dpapi"));
        fs::write(&file, "archive")?;
        fs::write(&other, "unrelated")?;
        purge_locked(offline(local.path())?)?;
        assert!(!file.exists());
        assert_eq!(fs::read(&other)?, b"unrelated");
    }
    Ok(())
}
