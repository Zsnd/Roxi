use super::*;
use crate::{
    model::{Server, Settings},
    storage,
    traffic::{Monthly, Split, Traffic},
};
use std::os::windows::fs::OpenOptionsExt;

#[test]
fn migrates_dpapi_traffic_and_cache_without_reencrypting_or_replaying_state() -> Result<()> {
    let local = tempfile::tempdir()?;
    let old = local.path().join("RouteX");
    fs::create_dir_all(old.join("rules/v2"))?;
    let saved = Settings {
        server: Some(Server {
            host: "example.org".into(),
            password: uuid::Uuid::new_v4().to_string(),
            ..Default::default()
        }),
        was_running: true,
        autostart: true,
        ..Default::default()
    };
    storage::save(&old, &saved)?;
    let total = Traffic {
        up: Split::new(120, 20, 100)?,
        down: Split::new(256, 200, 56)?,
        ..Default::default()
    };
    let month = Monthly {
        key: 202612,
        counts: Traffic {
            up: Split::new(40, 15, 25)?,
            down: Split::new(80, 70, 10)?,
            ..Default::default()
        },
    };
    storage::save_traffic(&old, &total, &month)?;
    let files = [
        "network-v1.dpapi",
        "adaptive-v1.dpapi",
        "adaptive-pending-v1.dpapi",
        "rules/v2/active.json",
        "rules/v2/test.mrs",
        "rules/active.json",
    ];
    for name in files {
        fs::write(old.join(name), name)?;
    }
    fs::create_dir(old.join("session-test"))?;
    fs::write(old.join("session-test/private.json"), [])?;
    fs::write(old.join("show-window"), [])?;
    fs::write(old.join("rules/v2/.update.tmp"), [])?;
    let session = open(local.path(), false, false)?.unwrap();
    assert_eq!(session.dir, local.path().join("Roxi"));
    for name in files
        .into_iter()
        .chain(["settings.dpapi", "traffic-v1.dpapi"])
    {
        let old_file = if name == "network-v1.dpapi" {
            assert!(!old.join(name).exists());
            let backup = fs::read_dir(&old)?
                .filter_map(Result::ok)
                .find(|f| {
                    f.file_name()
                        .to_string_lossy()
                        .starts_with("network-v1.migrated-")
                })
                .unwrap();
            backup.path()
        } else {
            old.join(name)
        };
        assert_eq!(fs::read(old_file)?, fs::read(session.dir.join(name))?);
    }
    for name in ["session-test", "show-window", "rules/v2/.update.tmp"] {
        assert!(!session.dir.join(name).exists());
    }
    let state = storage::load(&session.dir)?;
    assert!(state.was_running && state.autostart);
    assert!(state.server == saved.server);
    let (all, current) = storage::load_traffic(&session.dir)?;
    assert_eq!(all.up, total.up);
    assert_eq!(all.down, total.down);
    assert_eq!(current.key, month.key);
    assert_eq!(current.counts.down, month.counts.down);
    assert_eq!(current.counts.up, month.counts.up);
    fs::remove_file(session.dir.join("network-v1.dpapi"))?;
    fs::write(session.dir.join("settings.dpapi"), b"newer")?;
    drop(session);
    let reopened = open(local.path(), true, false)?.unwrap();
    assert!(!reopened.dir.join("network-v1.dpapi").exists());
    assert_eq!(fs::read(reopened.dir.join("settings.dpapi"))?, b"newer");
    Ok(())
}

#[test]
fn never_retire_a_different_or_unconfirmed_network_journal() -> Result<()> {
    let local = tempfile::tempdir()?;
    let new = local.path().join("Roxi");
    let old = local.path().join("RouteX");
    fs::create_dir(&new)?;
    fs::create_dir(&old)?;
    let journal = old.join("network-v1.dpapi");
    let current = new.join("network-v1.dpapi");
    fs::write(&journal, b"first")?;
    fs::write(&current, b"other")?;
    drop(open(local.path(), false, true)?);
    assert_eq!(fs::read(&journal)?, b"first");
    assert_eq!(fs::read(&current)?, b"other");
    fs::write(&current, b"first")?;
    let lock = acquire(&new, false, true)?.unwrap();
    assert!(open(local.path(), false, true)?.is_none());
    assert_eq!(fs::read(&journal)?, b"first");
    drop(lock);
    drop(open(local.path(), false, true)?);
    assert!(!journal.exists());
    assert_eq!(fs::read(current)?, b"first");
    Ok(())
}

#[test]
fn old_instance_blocks_migration_and_current_handles_second_activation() -> Result<()> {
    let local = tempfile::tempdir()?;
    let legacy = local.path().join("RouteX");
    let running = acquire(&legacy, false, false)?.unwrap();
    assert!(open(local.path(), false, false).is_err());
    assert!(open(local.path(), false, true)?.is_none());
    assert!(!legacy.join("show-window").exists());
    assert!(!local.path().join("Roxi").exists());
    drop(running);
    let current = open(local.path(), false, true)?.unwrap();
    assert!(acquire(&legacy, false, true)?.is_none());
    assert!(open(local.path(), false, true)?.is_none());
    assert!(!current.dir.join("show-window").exists());
    assert!(open(local.path(), false, false)?.is_none());
    assert!(current.dir.join("show-window").exists());
    drop(current);
    assert!(acquire(&legacy, false, true)?.is_some());
    Ok(())
}

#[test]
fn failed_copy_publishes_nothing_and_can_retry() -> Result<()> {
    let local = tempfile::tempdir()?;
    let old = local.path().join("RouteX");
    fs::create_dir(&old)?;
    fs::write(old.join("settings.dpapi"), b"settings")?;
    let stats = old.join("traffic-v1.dpapi");
    fs::write(&stats, b"traffic")?;
    let locked = fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(&stats)?;
    assert!(open(local.path(), false, false).is_err());
    assert!(!local.path().join("Roxi").exists());
    drop(locked);
    fs::write(&stats, b"updated")?;
    let profile = open(local.path(), false, false)?.unwrap();
    assert_eq!(fs::read(profile.dir.join("traffic-v1.dpapi"))?, b"updated");
    Ok(())
}

#[test]
fn clean_install_never_creates_an_old_directory() -> Result<()> {
    let local = tempfile::tempdir()?;
    let profile = open(local.path(), false, false)?.unwrap();
    assert!(profile.dir.join("instance.lock").exists());
    assert!(!local.path().join("RouteX").exists());
    Ok(())
}

#[test]
fn preexisting_roxi_data_is_never_merged_with_old_data() -> Result<()> {
    let local = tempfile::tempdir()?;
    let old = local.path().join("RouteX");
    let dir = local.path().join("Roxi");
    fs::create_dir(&old)?;
    fs::create_dir(&dir)?;
    fs::write(old.join("settings.dpapi"), b"old")?;
    fs::write(old.join("traffic-v1.dpapi"), b"old")?;
    fs::write(old.join("network-v1.dpapi"), b"stale")?;
    fs::write(dir.join("settings.dpapi"), b"current")?;
    fs::write(dir.join("traffic-v1.dpapi"), b"new")?;
    let current = open(local.path(), false, true)?.unwrap();
    assert_eq!(fs::read(current.dir.join("settings.dpapi"))?, b"current");
    assert_eq!(fs::read(current.dir.join("traffic-v1.dpapi"))?, b"new");
    assert!(!current.dir.join("network-v1.dpapi").exists());
    Ok(())
}

#[test]
fn empty_roxi_directory_is_not_an_existing_profile() -> Result<()> {
    let local = tempfile::tempdir()?;
    let old = local.path().join("RouteX");
    fs::create_dir(&old)?;
    fs::create_dir(local.path().join("Roxi"))?;
    fs::write(old.join("traffic-v1.dpapi"), b"totals")?;
    let current = open(local.path(), false, false)?.unwrap();
    assert_eq!(fs::read(current.dir.join("traffic-v1.dpapi"))?, b"totals");
    Ok(())
}

#[test]
fn single_instance_honors_startup_and_manual_activation() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let lock = acquire(dir.path(), false, false)?.unwrap();
    assert!(acquire(dir.path(), false, true)?.is_none());
    assert!(!dir.path().join("show-window").exists());
    assert!(acquire(dir.path(), false, false)?.is_none());
    assert!(dir.path().join("show-window").exists());
    drop(lock);
    assert!(acquire(dir.path(), false, false)?.is_some());
    Ok(())
}
