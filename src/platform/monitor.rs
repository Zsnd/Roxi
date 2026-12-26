//! Network eligibility for optional adaptive probes, independent of capture.
//! No raw profile names or identifiers leave the monitor.
use sha2::{Digest, Sha256};
use std::{
    sync::{
        Arc, OnceLock, Weak,
        atomic::{AtomicU64, Ordering},
        mpsc::{self, Sender, SyncSender},
    },
    thread,
    time::Duration,
};
use windows::{
    Networking::Connectivity::{
        NetworkConnectivityLevel as Level, NetworkCostType as Cost, NetworkInformation,
        NetworkStatusChangedEventHandler,
    },
    Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize},
};
use windows_sys::{
    Win32::{
        Foundation::NO_ERROR,
        NetworkManagement::{
            IpHelper::{ConvertInterfaceGuidToLuid, GetIfEntry2, MIB_IF_ROW2},
            Ndis::IfOperStatusUp,
        },
    },
    core::GUID,
};

/// An event revokes the whole live grant. Only the physical uplink's
/// fingerprint remains stable for a future session on the same network.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct NetworkStamp {
    epoch: u64,
    primary: u128,
    level: i32,
    pub scope: [u8; 32],
}

type Reply = Sender<(u64, Option<NetworkStamp>)>;
type Revoke = Box<dyn FnOnce() + Send>;

enum Request {
    Check(Reply),
    Arm(NetworkStamp, Revoke, Sender<bool>),
    Changed,
}

// windows-rs caches the NetworkInformation factory for the process. Tearing
// down the last MTA between sessions can invalidate that cached pointer.
// Keep one lazy MTA for the controller. A session owns its own subscription,
// generation and revocation closure, all released when its sender is dropped.
struct Watch {
    requests: mpsc::Receiver<Request>,
    epoch: Arc<AtomicU64>,
    wake: Weak<SyncSender<Request>>,
}

fn profile_worker() -> &'static SyncSender<Watch> {
    static WORKER: OnceLock<SyncSender<Watch>> = OnceLock::new();
    WORKER.get_or_init(|| {
        // The controller has one active session. One pending slot permits
        // immediate reconnect while the previous subscription unwinds.
        let (tx, sessions) = mpsc::sync_channel::<Watch>(1);
        let _ = thread::Builder::new()
            .name("network-profile".into())
            .spawn(move || {
                // SAFETY: this thread owns its MTA for its entire lifetime.
                // Elevation on the controller thread requires a separate STA.
                if unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.is_err() {
                    return;
                }
                for session in sessions {
                    if session.wake.strong_count() != 0 {
                        watch(session.requests, session.epoch, session.wake);
                    }
                }
                unsafe { RoUninitialize() };
            });
        tx
    })
}

pub struct NetworkMonitor {
    queries: Arc<SyncSender<Request>>,
    epoch: Arc<AtomicU64>,
}

impl NetworkMonitor {
    pub fn new() -> Self {
        let (tx, requests) = mpsc::sync_channel::<Request>(2);
        let queries = Arc::new(tx);
        let wake = Arc::downgrade(&queries);
        let epoch = Arc::new(AtomicU64::new(0));
        let _ = profile_worker().try_send(Watch {
            requests,
            epoch: epoch.clone(),
            wake,
        });
        Self { queries, epoch }
    }

    /// None disables adaptive activity. A slow or unavailable system service
    /// must never imply unmetered access or block shutdown indefinitely.
    pub fn stamp(&self) -> Option<NetworkStamp> {
        let (tx, rx) = mpsc::channel();
        self.queries.try_send(Request::Check(tx)).ok()?;
        let (before, result) = rx.recv_timeout(Duration::from_millis(500)).ok()?;
        if self.epoch.load(Ordering::Acquire) != before {
            return None;
        }
        result
    }

    pub fn same_epoch(&self, stamp: NetworkStamp) -> bool {
        self.epoch.load(Ordering::Acquire) == stamp.epoch
    }

    /// The watcher must acknowledge the current network before the first
    /// non-empty PUT. The closure is bound to that generation alone.
    pub fn arm(&self, stamp: NetworkStamp, revoke: impl FnOnce() + Send + 'static) -> bool {
        let (tx, rx) = mpsc::channel();
        self.queries
            .try_send(Request::Arm(stamp, Box::new(revoke), tx))
            .is_ok()
            && rx.recv_timeout(Duration::from_millis(500)).unwrap_or(false)
    }
}

fn watch(
    requests: mpsc::Receiver<Request>,
    epoch: Arc<AtomicU64>,
    wake: Weak<SyncSender<Request>>,
) {
    let events = epoch.clone();
    let handler = NetworkStatusChangedEventHandler::new(move |_| {
        events.fetch_add(1, Ordering::AcqRel);
        // Never perform HTTP or wait on the WinRT callback. A full queue
        // already wakes the watcher, which checks epoch on every message.
        if let Some(tx) = wake.upgrade() {
            let _ = tx.try_send(Request::Changed);
        }
        Ok(())
    });
    let Ok(token) = NetworkInformation::NetworkStatusChanged(&handler) else {
        return;
    };
    epoch.fetch_add(1, Ordering::AcqRel);
    serve(requests, &epoch, read);
    let _ = NetworkInformation::RemoveNetworkStatusChanged(token);
}

fn serve(
    requests: mpsc::Receiver<Request>,
    epoch: &AtomicU64,
    query: impl Fn(u64) -> Option<NetworkStamp>,
) {
    let mut observed = None;
    let mut armed: Option<(u64, Revoke)> = None;
    for request in requests {
        let before = epoch.load(Ordering::Acquire);
        if armed.as_ref().is_some_and(|(at, _)| *at != before)
            && let Some((_, revoke)) = armed.take()
        {
            revoke();
        }
        match request {
            Request::Changed => {}
            Request::Check(reply) => {
                let stamp = query(before);
                observed = stamp.map(|value| (before, value));
                let _ = reply.send((before, stamp));
            }
            Request::Arm(stamp, revoke, reply) => {
                let ok = armed.is_none()
                    && observed == Some((before, stamp))
                    && before == epoch.load(Ordering::Acquire);
                if ok {
                    armed = Some((before, revoke));
                }
                let _ = reply.send(ok);
            }
        }
    }
}

#[derive(Clone, Copy)]
struct Link {
    adapter: u128,
    network: u128,
    level: Level,
    hardware: bool,
    roxi: bool,
    unrestricted: bool,
}

fn unrestricted(
    cost: Cost,
    roaming: bool,
    over: bool,
    approaching: bool,
    restricted: bool,
) -> bool {
    cost == Cost::Unrestricted && !roaming && !over && !approaching && !restricted
}

fn read(epoch: u64) -> Option<NetworkStamp> {
    let primary = NetworkInformation::GetInternetConnectionProfile()
        .ok()?
        .NetworkAdapter()
        .ok()?
        .NetworkAdapterId()
        .ok()?
        .to_u128();
    let profiles = NetworkInformation::GetConnectionProfiles().ok()?;
    let mut links = Vec::new();
    for i in 0..profiles.Size().ok()? {
        let profile = profiles.GetAt(i).ok()?;
        let level = profile.GetNetworkConnectivityLevel().ok()?;
        if level == Level::None {
            continue;
        }
        let adapter = profile.NetworkAdapter().ok()?;
        let id = adapter.NetworkAdapterId().ok()?.to_u128();
        let guid = GUID::from_u128(id);
        let mut row = MIB_IF_ROW2::default();
        // SAFETY: valid, aligned input GUID and output structures. The LUID
        // is examined only after successful conversion.
        if unsafe { ConvertInterfaceGuidToLuid(&guid, &mut row.InterfaceLuid) } != NO_ERROR
            || unsafe { GetIfEntry2(&mut row) } != NO_ERROR
            || row.OperStatus != IfOperStatusUp
        {
            return None;
        }
        // The low bit of MIB_IF_ROW2.InterfaceAndOperStatusFlags is
        // HardwareInterface. A virtual Ethernet adapter can share the same
        // IANA interface type as a physical one.
        let hardware = row.InterfaceAndOperStatusFlags._bitfield & 1 != 0;
        let alias = row.Alias.split(|unit| *unit == 0).next()?;
        let roxi = !hardware && String::from_utf16(alias).ok()?.eq_ignore_ascii_case("Roxi");
        if !hardware && !roxi && level == Level::LocalAccess {
            continue;
        }
        // A virtual adapter's apparent cost cannot vouch for its underlay.
        let allowed = if hardware {
            let cost = profile.GetConnectionCost().ok()?;
            unrestricted(
                cost.NetworkCostType().ok()?,
                cost.Roaming().ok()?,
                cost.OverDataLimit().ok()?,
                cost.ApproachingDataLimit().ok()?,
                cost.BackgroundDataUsageRestricted().ok()?,
            )
        } else {
            false
        };
        links.push(Link {
            adapter: id,
            // Roxi may not have an NLM network GUID of its own. Only the
            // physical network is eligible to supply this part of the key.
            network: if hardware {
                adapter.NetworkItem().ok()?.NetworkId().ok()?.to_u128()
            } else {
                0
            },
            level,
            hardware,
            roxi,
            unrestricted: allowed,
        });
    }
    select(primary, &links, epoch)
}

fn select(primary: u128, links: &[Link], epoch: u64) -> Option<NetworkStamp> {
    let selected = links.iter().find(|link| link.adapter == primary)?;
    if primary == 0
        || selected.level != Level::InternetAccess
        || links
            .iter()
            .any(|l| !l.hardware && !l.roxi && l.level != Level::LocalAccess)
    {
        return None;
    }
    let mut physical = links.iter().filter(|link| link.hardware);
    let uplink = physical.next()?;
    if physical.next().is_some()
        || !uplink.unrestricted
        || uplink.network == 0
        || uplink.adapter == 0
        || !(uplink.level == Level::InternetAccess
            || (selected.roxi && uplink.level == Level::LocalAccess))
    {
        return None;
    }
    let scope = Sha256::new()
        .chain_update(uplink.adapter.to_be_bytes())
        .chain_update(uplink.network.to_be_bytes())
        .finalize()
        .into();
    Some(NetworkStamp {
        epoch,
        primary,
        level: uplink.level.0,
        scope,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn network_event_revokes_once_without_the_controller_polling() {
        let (tx, requests) = mpsc::sync_channel(4);
        let epoch = Arc::new(AtomicU64::new(1));
        let watcher = epoch.clone();
        let thread = thread::spawn(move || serve(requests, &watcher, |n| select(1, &[WIFI], n)));
        let monitor = NetworkMonitor {
            queries: Arc::new(tx),
            epoch,
        };
        let notify = || {
            monitor.epoch.fetch_add(1, Ordering::AcqRel);
            monitor.queries.try_send(Request::Changed).unwrap();
        };
        let old_stamp = monitor.stamp().unwrap();
        assert!(monitor.same_epoch(old_stamp));
        notify();
        assert!(!monitor.same_epoch(old_stamp));
        assert!(!monitor.arm(old_stamp, || panic!("stale stamp armed")));
        let stamp = monitor.stamp().unwrap();
        let (out, received) = mpsc::channel();
        let first = out.clone();
        assert!(monitor.arm(stamp, move || first.send(2).unwrap()));
        assert!(!monitor.arm(stamp, || panic!("armed twice")));
        notify();
        notify();
        assert_eq!(received.recv_timeout(Duration::from_secs(1)).unwrap(), 2);
        let fresh = monitor.stamp().unwrap();
        assert!(monitor.arm(fresh, move || out.send(4).unwrap()));
        // Even a delayed/coalesced wake must not revoke the next grant.
        monitor.queries.try_send(Request::Changed).unwrap();
        assert_eq!(monitor.stamp(), Some(fresh));
        assert!(received.try_recv().is_err());
        notify();
        assert_eq!(received.recv_timeout(Duration::from_secs(1)).unwrap(), 4);
        drop(monitor);
        thread.join().unwrap();
    }

    const WIFI: Link = Link {
        adapter: 1,
        network: 10,
        level: Level::InternetAccess,
        hardware: true,
        roxi: false,
        unrestricted: true,
    };
    const TUN: Link = Link {
        adapter: 2,
        network: 0,
        level: Level::InternetAccess,
        hardware: false,
        roxi: true,
        unrestricted: false,
    };

    #[test]
    fn only_known_unrestricted_cost_is_eligible() {
        for cost in [Cost::Unknown, Cost::Fixed, Cost::Variable, Cost(-1)] {
            assert!(!unrestricted(cost, false, false, false, false));
        }
        for i in 0..16 {
            assert_eq!(
                unrestricted(
                    Cost::Unrestricted,
                    i & 1 != 0,
                    i & 2 != 0,
                    i & 4 != 0,
                    i & 8 != 0
                ),
                i == 0
            );
        }
    }

    #[test]
    fn require_one_identified_physical_uplink_even_with_tun() {
        let behind = Link {
            level: Level::LocalAccess,
            ..WIFI
        };
        let metered = Link {
            unrestricted: false,
            ..WIFI
        };
        let second = Link { adapter: 3, ..WIFI };
        let other_vpn = Link { roxi: false, ..TUN };
        let local_virtual = Link {
            level: Level::LocalAccess,
            ..other_vpn
        };
        assert!(select(1, &[WIFI, local_virtual], 0).is_some());
        assert!(select(2, &[TUN, behind], 0).is_some());
        assert!(select(2, &[WIFI, TUN], 0).is_some());
        for links in [
            &[][..],
            &[behind],
            &[metered],
            &[WIFI, second],
            &[WIFI, other_vpn],
            &[Link { network: 0, ..WIFI }],
            &[Link {
                level: Level::ConstrainedInternetAccess,
                ..WIFI
            }],
        ] {
            assert_eq!(select(1, links, 0), None);
        }
        assert_eq!(select(2, &[TUN], 0), None);
        assert_eq!(select(2, &[TUN, metered], 0), None);
        assert_eq!(select(2, &[WIFI, other_vpn], 0), None);
        assert_eq!(select(99, &[WIFI], 0), None);
    }

    #[test]
    fn cached_choices_follow_only_the_same_physical_network_across_epochs_and_tun() {
        let scope = |primary, links: &[Link], epoch| select(primary, links, epoch).unwrap().scope;
        let home = scope(1, &[WIFI], 7);
        assert_eq!(home, scope(1, &[WIFI], 8));
        assert_eq!(
            home,
            scope(
                2,
                &[
                    TUN,
                    Link {
                        level: Level::LocalAccess,
                        ..WIFI
                    }
                ],
                3
            )
        );
        assert_ne!(
            home,
            scope(
                1,
                &[Link {
                    network: 11,
                    ..WIFI
                }],
                7
            )
        );
        assert_ne!(home, scope(3, &[Link { adapter: 3, ..WIFI }], 7));
    }

    #[test]
    fn winrt_identity_and_event_generation_invalidate_previous_samples() {
        let stamp = select(1, &[WIFI], 7).unwrap();
        assert_ne!(select(1, &[WIFI], 8), Some(stamp));
        assert_ne!(
            select(
                1,
                &[Link {
                    network: 11,
                    ..WIFI
                }],
                7
            ),
            Some(stamp)
        );
        assert_ne!(select(2, &[TUN, WIFI], 7), Some(stamp));
    }

    #[test]
    #[ignore = "Read-only Windows WinRT connectivity integration check"]
    fn winrt_monitor_queries_without_taking_over_the_adapter() {
        for round in 0..10 {
            let monitor = NetworkMonitor::new();
            let result = monitor.stamp();
            assert!(
                monitor.epoch.load(Ordering::Acquire) > 0,
                "event registration failed on start {round}"
            );
            if let Some(stamp) = result {
                let (tx, rx) = mpsc::channel::<()>();
                assert!(monitor.arm(stamp, move || drop(tx)));
                drop(monitor);
                // Wait for callback disposal to exercise a real stop and
                // restart, not just two overlapping subscriptions.
                assert_eq!(
                    rx.recv_timeout(Duration::from_secs(2)),
                    Err(mpsc::RecvTimeoutError::Disconnected)
                );
            }
        }
    }
}
