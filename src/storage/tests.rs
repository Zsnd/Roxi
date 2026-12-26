use super::*;

fn damaged_files(dir: &Path) -> Result<Vec<std::path::PathBuf>> {
    let mut files = Vec::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with("settings-damaged-") && name.ends_with(".dpapi") {
            files.push(entry.path());
        }
    }
    Ok(files)
}

#[test]
fn restore_damaged_preserves_each_original_and_only_replaces_settings() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let d = dir.path();
    let password = "new-configuration-test-secret";
    let settings = Settings {
        server: Some(Server {
            host: "example.org".into(),
            password: password.into(),
            ..Default::default()
        }),
        ..Default::default()
    };
    fs::write(d.join(TRAFFIC_FILE), b"counters")?;
    let mut originals = vec![
        b"damaged".to_vec(),
        vec![],
        platform::protect(b"not JSON")?,
        platform::protect(&serde_json::to_vec(&Settings {
            server: Some(Server::default()),
            ..Default::default()
        })?)?,
    ];
    for original in &originals {
        fs::write(d.join(FILE), original)?;
        assert!(load(d).is_err());
        restore_damaged(d, &settings)?;
        assert!(load(d)? == settings);
        let bytes = fs::read(d.join(FILE))?;
        assert!(
            !bytes
                .windows(password.len())
                .any(|w| w == password.as_bytes())
        );
        assert_eq!(fs::read(d.join(TRAFFIC_FILE))?, b"counters");
    }
    let mut retained = damaged_files(d)?
        .into_iter()
        .map(fs::read)
        .collect::<io::Result<Vec<_>>>()?;
    originals.sort();
    retained.sort();
    assert_eq!(originals, retained);
    assert_eq!(fs::read_dir(d)?.count(), retained.len() + 2);
    Ok(())
}

#[test]
fn restore_damaged_refuses_missing_changed_locked_or_invalid_replacement() -> Result<()> {
    use std::os::windows::fs::OpenOptionsExt;
    let dir = tempfile::tempdir()?;
    let d = dir.path();
    let path = d.join(FILE);
    let s = Settings::default();
    assert!(restore_damaged(d, &s).is_err());
    assert!(!path.exists());
    fs::write(&path, b"corrupt")?;
    assert!(load(d).is_err());
    save(d, &s)?;
    let changed = fs::read(&path)?;
    assert!(restore_damaged(d, &s).is_err());
    assert_eq!(fs::read(&path)?, changed);
    fs::write(&path, b"corrupt")?;
    for share in [0, 1, 7] {
        let lock = fs::OpenOptions::new()
            .read(true)
            .share_mode(share)
            .open(&path)?;
        assert!(restore_damaged(d, &s).is_err());
        drop(lock);
        assert_eq!(fs::read(&path)?, b"corrupt");
    }
    let invalid = Settings {
        server: Some(Server::default()),
        ..s
    };
    assert!(restore_damaged(d, &invalid).is_err());
    assert_eq!(fs::read(&path)?, b"corrupt");
    assert_eq!(fs::read_dir(d)?.count(), 1);
    Ok(())
}

#[test]
fn restore_damaged_refuses_linked_and_readonly_files() -> Result<()> {
    use std::os::windows::fs::symlink_file;
    let dir = tempfile::tempdir()?;
    let d = dir.path();
    let target = d.join("other.dpapi");
    let path = d.join(FILE);
    fs::write(&target, b"other")?;
    fs::hard_link(&target, &path)?;
    assert!(restore_damaged(d, &Settings::default()).is_err());
    fs::remove_file(&path)?;
    match symlink_file(&target, &path) {
        Ok(()) => {
            assert!(restore_damaged(d, &Settings::default()).is_err());
            fs::remove_file(&path)?;
        }
        // Non-admin accounts may lack SeCreateSymbolicLinkPrivilege.
        Err(e) if e.raw_os_error() == Some(1314) => {}
        Err(e) => return Err(e.into()),
    }
    assert_eq!(fs::read(&target)?, b"other");
    fs::write(&path, b"corrupt")?;
    let normal = fs::metadata(&path)?.permissions();
    let mut readonly = normal.clone();
    readonly.set_readonly(true);
    fs::set_permissions(&path, readonly)?;
    let result = restore_damaged(d, &Settings::default());
    fs::set_permissions(&path, normal)?;
    assert!(result.is_err());
    assert_eq!(fs::read(&path)?, b"corrupt");
    assert!(damaged_files(d)?.is_empty());
    Ok(())
}

fn route(n: u8, expires_ms: i64) -> Memory {
    Memory {
        host: format!("cdn{n}.example.org"),
        process: r"C:\Test\browser.exe".into(),
        pin: "8.8.8.8".into(),
        family: "unknown".into(),
        expires_ms,
    }
}

#[test]
fn route_cache_reloads_after_read_lock_and_keeps_both_scopes() -> Result<()> {
    use std::os::windows::fs::OpenOptionsExt;
    for network in [[1; 32], [2; 32]] {
        let d = tempfile::tempdir()?;
        let dir = d.path();
        let node = Server::default();
        RouteCache::open(dir, [1; 32], &node, 100).checkpoint(dir, vec![route(1, 0)], 101)?;
        let lock = fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(dir.join(ROUTES_FILE))?;
        let mut cache = RouteCache::open(dir, network, &node, 102);
        assert!(cache.rows().is_empty());
        assert!(cache.checkpoint(dir, vec![route(2, 0)], 103).is_err());
        drop(lock);
        cache.checkpoint(dir, vec![route(2, 0)], 104)?;
        // The running lab has never seen route 1 and must not clear it
        // on the next ordinary checkpoint either.
        cache.checkpoint(dir, vec![route(3, 0)], 105)?;
        let home = RouteCache::open(dir, [1; 32], &node, 106);
        if network == [1; 32] {
            assert_eq!(home.rows(), &[route(3, 0), route(1, 0)]);
        } else {
            assert_eq!(home.rows(), &[route(1, 0)]);
            assert_eq!(
                RouteCache::open(dir, network, &node, 106).rows(),
                &[route(3, 0)]
            );
        }
    }
    Ok(())
}

#[test]
fn repeated_read_locks_preserve_withdrawals_before_recovery() -> Result<()> {
    use std::os::windows::fs::OpenOptionsExt;
    let d = tempfile::tempdir()?;
    let dir = d.path();
    let node = Server::default();
    RouteCache::open(dir, [1; 32], &node, 100).checkpoint(
        dir,
        vec![route(1, 0), route(2, 0)],
        101,
    )?;
    let lock = fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(dir.join(ROUTES_FILE))?;
    let mut cache = RouteCache::open(dir, [1; 32], &node, 102);
    let mut replacement = route(1, 0);
    replacement.pin = "9.9.9.9".into();
    assert!(cache.checkpoint(dir, vec![replacement], 103).is_err());
    assert!(cache.checkpoint(dir, vec![], 104).is_err());
    drop(lock);
    cache.checkpoint(dir, vec![], 105)?;
    assert_eq!(
        RouteCache::open(dir, [1; 32], &node, 106).rows(),
        &[route(2, 0)]
    );
    Ok(())
}

#[test]
fn locked_pending_cannot_overrule_newer_main_on_restart() -> Result<()> {
    use std::os::windows::fs::OpenOptionsExt;
    for keep in [vec![], vec![route(2, 0)]] {
        let d = tempfile::tempdir()?;
        let dir = d.path();
        let node = Server::default();
        let mut cache = RouteCache::open(dir, [1; 32], &node, 100);
        cache.checkpoint(dir, vec![route(3, 0)], 101)?;
        let main = fs::OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(dir.join(ROUTES_FILE))?;
        assert!(
            cache
                .checkpoint(dir, vec![route(1, 0), route(2, 0)], 102)
                .is_err()
        );
        drop(main);
        let pending = fs::OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(dir.join(PENDING_ROUTES))?;
        // The old pending file cannot be removed or overwritten, but the
        // new main snapshot must still take precedence, even if empty.
        assert!(cache.finish(dir, &keep, &[], 103).is_err());
        drop(cache);
        assert_eq!(RouteCache::open(dir, [1; 32], &node, 104).rows(), keep);
        drop(pending);
        assert_eq!(RouteCache::open(dir, [1; 32], &node, 105).rows(), keep);
        assert!(!dir.join(PENDING_ROUTES).exists());
        assert_eq!(dir.join(ROUTES_FILE).exists(), !keep.is_empty());
    }
    Ok(())
}

#[test]
fn route_cache_late_read_does_not_resurrect_replaced_preference() -> Result<()> {
    use std::os::windows::fs::OpenOptionsExt;
    let d = tempfile::tempdir()?;
    let dir = d.path();
    let node = Server::default();
    RouteCache::open(dir, [1; 32], &node, 100).checkpoint(
        dir,
        vec![route(1, 0), route(2, 0)],
        101,
    )?;
    let lock = fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(dir.join(ROUTES_FILE))?;
    let mut cache = RouteCache::open(dir, [1; 32], &node, 102);
    drop(lock);
    let mut replacement = route(1, 0);
    replacement.pin = "9.9.9.9".into();
    cache.checkpoint(dir, vec![replacement.clone()], 103)?;
    assert_eq!(cache.rows(), &[replacement, route(2, 0)]);
    cache.checkpoint(dir, vec![], 104)?;
    assert_eq!(
        RouteCache::open(dir, [1; 32], &node, 105).rows(),
        &[route(2, 0)]
    );
    Ok(())
}

#[test]
fn route_cache_locked_empty_save_does_not_replay_or_mask_later_changes() -> Result<()> {
    use std::os::windows::fs::OpenOptionsExt;
    let d = tempfile::tempdir()?;
    let dir = d.path();
    let node = Server::default();
    let mut cache = RouteCache::open(dir, [1; 32], &node, 100);
    cache.checkpoint(dir, vec![route(1, 0)], 101)?;
    let lock = fs::OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(dir.join(ROUTES_FILE))?;
    assert!(cache.checkpoint(dir, vec![], 102).is_err());
    assert!(RouteCache::open(dir, [1; 32], &node, 103).rows().is_empty());
    let mut cache = RouteCache::open(dir, [2; 32], &node, 104);
    assert!(cache.checkpoint(dir, vec![route(3, 0)], 105).is_err());
    drop(lock);
    let home = RouteCache::open(dir, [1; 32], &node, 106);
    assert!(home.rows().is_empty());
    assert_eq!(
        RouteCache::open(dir, [2; 32], &node, 107).rows(),
        &[route(3, 0)]
    );
    assert_eq!(fs::read_dir(dir)?.count(), 1);
    Ok(())
}

#[test]
fn pending_route_lock_never_unmasks_revoked_main_snapshot() -> Result<()> {
    use std::os::windows::fs::OpenOptionsExt;
    let d = tempfile::tempdir()?;
    let dir = d.path();
    let node = Server::default();
    let mut home = RouteCache::open(dir, [1; 32], &node, 100);
    home.checkpoint(dir, vec![route(1, 0)], 101)?;
    let main = fs::OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(dir.join(ROUTES_FILE))?;
    assert!(home.checkpoint(dir, vec![route(2, 0)], 102).is_err());
    drop(main);
    let pending = fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(dir.join(PENDING_ROUTES))?;
    let mut office = RouteCache::open(dir, [2; 32], &node, 103);
    assert!(RouteCache::open(dir, [1; 32], &node, 103).rows().is_empty());
    assert!(office.checkpoint(dir, vec![route(3, 0)], 104).is_err());
    drop(pending);
    office.finish(dir, &[route(3, 0)], &[], 105)?;
    assert_eq!(
        RouteCache::open(dir, [1; 32], &node, 106).rows(),
        &[route(2, 0)]
    );
    assert_eq!(
        RouteCache::open(dir, [2; 32], &node, 106).rows(),
        &[route(3, 0)]
    );
    Ok(())
}

#[test]
fn route_cache_pending_snapshot_stays_private_and_is_purged_on_disable() -> Result<()> {
    use std::os::windows::fs::OpenOptionsExt;
    let d = tempfile::tempdir()?;
    let dir = d.path();
    let node = Server::default();
    let mut cache = RouteCache::open(dir, [1; 32], &node, 100);
    cache.checkpoint(dir, vec![route(1, 0)], 101)?;
    let lock = fs::OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(dir.join(ROUTES_FILE))?;
    assert!(cache.checkpoint(dir, vec![route(2, 0)], 102).is_err());
    let pending = fs::read(dir.join("adaptive-pending-v1.dpapi"))?;
    assert!(!String::from_utf8_lossy(&pending).contains("browser.exe"));
    assert!(String::from_utf8_lossy(&platform::unprotect(&pending)?).contains("cdn2.example.org"));
    drop(lock);
    forget_routes(dir)?;
    assert!(RouteCache::open(dir, [1; 32], &node, 103).rows().is_empty());
    assert_eq!(fs::read_dir(dir)?.count(), 0);
    Ok(())
}

#[test]
fn opening_one_profile_migrates_valid_old_routes_in_other_networks_once() -> Result<()> {
    let d = tempfile::tempdir()?;
    let dir = d.path();
    let node = Server::default();
    let home = RouteCache::open(dir, [1; 32], &node, 100);
    let office = RouteCache::open(dir, [2; 32], &node, 100);
    let legacy = vec![
        Scope {
            key: home.key,
            routes: vec![route(1, 200), route(2, 1000)],
        },
        Scope {
            key: office.key,
            routes: vec![route(3, 500), route(4, 604_800_201)],
        },
    ];
    let path = dir.join(ROUTES_FILE);
    fs::write(&path, platform::protect(&serde_json::to_vec(&legacy)?)?)?;
    assert_eq!(
        RouteCache::open(dir, [1; 32], &node, 200).rows(),
        &[route(2, 0)]
    );
    let first = fs::read(&path)?;
    assert_eq!(
        RouteCache::open(dir, [2; 32], &node, 63_072_000_000).rows(),
        &[route(3, 0)]
    );
    assert_eq!(fs::read(&path)?, first);
    Ok(())
}

#[test]
fn remembered_ip_roundtrips_through_dpapi_into_next_years_lab() -> Result<()> {
    let d = tempfile::tempdir()?;
    let dir = d.path();
    let node = Server {
        host: "node.example.com".into(),
        ..Default::default()
    };
    let scope = [82; 32];
    let row = Memory {
        host: "8.8.8.8:8443".into(),
        process: "dl.exe".into(),
        pin: "8.8.8.8".into(),
        family: "v4".into(),
        expires_ms: 0,
    };
    RouteCache::open(dir, scope, &node, 11_000).checkpoint(dir, vec![row.clone()], 11_000)?;
    let next_year = 366 * 86_400_000i64;
    let stored = RouteCache::open(dir, scope, &node, next_year);
    let mut lab = roxi_routing::Lab::default();
    lab.begin();
    lab.restore(stored.rows().to_vec(), next_year);
    assert_eq!(lab.seeds(), &[row]);
    Ok(())
}

#[test]
fn route_cache_survives_restart_without_writing_plaintext_or_unchanged_records() -> Result<()> {
    let d = tempfile::tempdir()?;
    let dir = d.path();
    let node = Server {
        host: "node.example.org".into(),
        sni: "vpn.example.org".into(),
        ..Default::default()
    };
    let mut cache = RouteCache::open(dir, [1; 32], &node, 100);
    assert!(cache.rows().is_empty());
    cache.checkpoint(dir, vec![route(1, 0)], 100)?;
    let path = dir.join(ROUTES_FILE);
    let cipher = fs::read(&path)?;
    let clear = platform::unprotect(&cipher)?;
    assert!(String::from_utf8_lossy(&clear).contains("cdn1.example.org"));
    for text in [&cipher, &clear] {
        let text = String::from_utf8_lossy(text);
        assert!(!text.contains("node.example.org") && !text.contains("vpn.example.org"));
    }
    assert!(!String::from_utf8_lossy(&cipher).contains("browser.exe"));
    let mut restored = RouteCache::open(dir, [1; 32], &node, 101);
    assert_eq!(restored.rows(), &[route(1, 0)]);
    restored.checkpoint(dir, vec![route(1, 0)], 102)?;
    assert_eq!(cipher, fs::read(path)?);
    Ok(())
}

#[test]
fn route_cache_isolates_network_and_server_and_forgets_revoked_entries() -> Result<()> {
    let d = tempfile::tempdir()?;
    let dir = d.path();
    let node = Server {
        host: "server.example.org".into(),
        ..Default::default()
    };
    let mut home = RouteCache::open(dir, [1; 32], &node, 100);
    home.checkpoint(dir, vec![route(2, 0)], 100)?;
    for other in [
        Server {
            host: "other.example.org".into(),
            ..node.clone()
        },
        Server {
            port: 8443,
            ..node.clone()
        },
        Server {
            sni: "sni.example.org".into(),
            ..node.clone()
        },
    ] {
        assert!(
            RouteCache::open(dir, [1; 32], &other, 120)
                .rows()
                .is_empty()
        );
    }
    let mut office = RouteCache::open(dir, [2; 32], &node, 120);
    assert!(office.rows().is_empty());
    office.checkpoint(dir, vec![route(3, 0)], 120)?;
    let mut home = RouteCache::open(dir, [1; 32], &node, 200);
    assert_eq!(home.rows(), &[route(2, 0)]);
    home.checkpoint(dir, vec![], 202)?;
    assert!(RouteCache::open(dir, [1; 32], &node, 203).rows().is_empty());
    assert_eq!(
        RouteCache::open(dir, [2; 32], &node, 204).rows(),
        &[route(3, 0)]
    );
    let mut office = RouteCache::open(dir, [2; 32], &node, 63_072_000_000);
    assert_eq!(office.rows(), &[route(3, 0)]);
    office.checkpoint(dir, vec![], 63_072_000_000)?;
    assert!(!dir.join(ROUTES_FILE).exists());
    Ok(())
}

#[test]
fn route_cache_relearns_after_corruption_and_bounds_disk_history() -> Result<()> {
    let d = tempfile::tempdir()?;
    let dir = d.path();
    let node = Server::default();
    let path = dir.join(ROUTES_FILE);
    fs::write(&path, b"corrupt")?;
    assert!(RouteCache::open(dir, [1; 32], &node, 100).rows().is_empty());
    for n in 1..=9 {
        let mut cache = RouteCache::open(dir, [n; 32], &node, 100);
        cache.checkpoint(dir, (1..=65).map(|i| route(i, 1000)).collect(), 100)?;
    }
    assert!(RouteCache::open(dir, [1; 32], &node, 102).rows().is_empty());
    assert_eq!(RouteCache::open(dir, [2; 32], &node, 102).rows().len(), 64);
    assert_eq!(RouteCache::open(dir, [9; 32], &node, 102).rows().len(), 64);
    Ok(())
}

#[test]
fn old_shadowed_rules_are_kept_disabled_without_discarding_the_profile() -> Result<()> {
    use crate::model::{Exit, Rule, RuleKind};
    let d = tempfile::tempdir()?;
    let mut s = Settings {
        was_running: true,
        adaptive: false,
        ..Default::default()
    };
    for ip in ["100.64.1.2/32", "8.8.8.8/32"] {
        s.rules.push(Rule {
            kind: RuleKind::Cidr,
            value: ip.into(),
            exit: Exit::Proxy,
            enabled: true,
        });
    }
    fs::write(
        d.path().join(FILE),
        platform::protect(&serde_json::to_vec(&s)?)?,
    )?;
    let new = load(d.path())?;
    assert!(new.was_running && !new.adaptive);
    assert_eq!(new.rules.len(), 2);
    assert!(!new.rules[0].enabled && new.rules[1].enabled);
    save(d.path(), &new)?;
    assert_eq!(load(d.path())?.rules, new.rules);
    Ok(())
}
#[test]
fn older_invalid_ca_stays_editable_but_cannot_be_used_or_auto_started() -> Result<()> {
    let d = tempfile::tempdir()?;
    let pem = "-----BEGIN CERTIFICATE-----\nYWJj\n-----END CERTIFICATE-----";
    let s = Settings {
        was_running: true,
        server: Some(Server {
            host: "example.org".into(),
            password: "fixture".into(),
            ca_pem: pem.into(),
            ..Default::default()
        }),
        ..Default::default()
    };
    fs::write(
        d.path().join(FILE),
        platform::protect(&serde_json::to_vec(&s)?)?,
    )?;
    let mut saved = load(d.path())?;
    assert!(!saved.was_running);
    assert!(saved.validate().is_err());
    let node = saved.server.as_mut().unwrap();
    assert_eq!(node.ca_pem, pem);
    node.ca_pem = include_str!("../../tests/fixtures/test-ca.pem").into();
    save(d.path(), &saved)?;
    assert!(load(d.path())?.validate().is_ok());
    Ok(())
}
#[test]
fn monthly_migration_persists_and_rolls_across_year() -> Result<()> {
    let d = tempfile::tempdir()?;
    let old = Split::new(123, 120, 3)?;
    fs::write(
        d.path().join(TRAFFIC_FILE),
        platform::protect(&serde_json::to_vec(&(old, old))?)?,
    )?;
    let (mut all, mut month) = load_traffic(d.path())?;
    assert_eq!(all.down, old);
    assert_eq!(month.counts.down.total, 0);
    month.roll(202612);
    all.accumulate((old, old))?;
    month.counts.accumulate((old, old))?;
    save_traffic(d.path(), &all, &month)?;
    let (all, mut restored) = load_traffic(d.path())?;
    assert_eq!(restored.counts.down, old);
    assert!(!restored.roll(202612));
    assert!(restored.roll(202701));
    assert_eq!(restored.counts.down.total, 0);
    assert_eq!(all.down.total, 246);
    Ok(())
}
#[test]
fn ignore_retired_startup_flags_in_existing_profiles() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let data = br#"{"autostart":true,"auto_connect":true,"start_hidden":true,"test_url":"https://old.test/unused"}"#;
    fs::write(dir.path().join(FILE), platform::protect(data)?)?;
    let settings = load(dir.path())?;
    assert!(settings.autostart);
    assert!(!settings.was_running);
    assert!(serde_json::to_value(&settings)?.get("test_url").is_none());
    let saved = serde_json::to_value(&settings)?;
    assert!(saved.get("auto_connect").is_none() && saved.get("start_hidden").is_none());
    Ok(())
}
#[test]
fn dpapi_roundtrip_and_remove() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let key = "roxi-fixture-dont-log";
    let mut settings = Settings {
        server: Some(Server {
            host: "example.test".into(),
            password: key.into(),
            ..Default::default()
        }),
        ..Default::default()
    };
    save(d, &settings).unwrap();
    assert!(load(d).unwrap() == settings);
    let data = fs::read(d.join(FILE)).unwrap();
    assert!(!data.windows(key.len()).any(|x| x == key.as_bytes()));
    settings.server = None;
    save(d, &settings).unwrap();
    assert!(load(d).unwrap().server.is_none());
    fs::write(d.join(FILE), b"malformed").unwrap();
    assert!(load(d).is_err());
}

#[test]
fn oversized_original_is_archived_without_loading_it_into_memory() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join(FILE);
    let size = MAX_SETTINGS_BYTES as u64 + 1;
    fs::File::create(&file)?.set_len(size)?;
    assert!(load(dir.path()).is_err());
    restore_damaged(dir.path(), &Settings::default())?;
    assert!(load(dir.path()).is_ok());
    assert!(fs::read_dir(dir.path())?.flatten().any(|e| {
        e.file_name()
            .to_string_lossy()
            .starts_with("settings-damaged-")
            && e.metadata().unwrap().len() == size
    }));
    Ok(())
}

#[test]
fn misplaced_protected_records_never_become_empty_settings() -> Result<()> {
    let dir = tempfile::tempdir()?;
    for payload in [
        r#"{"format":"Roxi/config/1","server":null}"#,
        r#"{"revision":4,"entries":[]}"#,
        r#"{"total":[],"monthly":[]}"#,
    ] {
        fs::write(
            dir.path().join(FILE),
            platform::protect(payload.as_bytes())?,
        )?;
        assert!(load(dir.path()).is_err());
    }
    assert!(decode_settings(br#"{"autostart":true,"future":1}"#)?.autostart);
    Ok(())
}
#[test]
fn monthly_exits_must_fit_each_cumulative_exit() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let all = Traffic {
        up: Split::new(100, 90, 10)?,
        ..Default::default()
    };
    let month = Monthly {
        key: 202612,
        counts: Traffic {
            up: Split::new(90, 0, 90)?,
            ..Default::default()
        },
    };
    save_traffic(dir.path(), &all, &month)?;
    assert!(load_traffic(dir.path()).is_err());
    Ok(())
}
