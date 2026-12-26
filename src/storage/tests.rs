use super::*;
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
