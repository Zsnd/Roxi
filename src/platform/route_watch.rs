//! Prompt the existing ownership and IP stack checks after an IP Helper change.
//! The five-second poll still covers registration failures and proxy edits.
use std::{
    ffi::c_void,
    ptr::{null, null_mut},
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{HANDLE, NO_ERROR},
    NetworkManagement::IpHelper::{
        CancelMibChangeNotify2, MIB_IPFORWARD_ROW2, MIB_IPINTERFACE_ROW, MIB_NOTIFICATION_TYPE,
        MIB_UNICASTIPADDRESS_ROW, NotifyIpInterfaceChange, NotifyRouteChange2,
        NotifyUnicastIpAddressChange,
    },
    Networking::WinSock::AF_UNSPEC,
};

// A late callback can request a redundant check but never refers to a
// dropped session. Do not inspect the OS-owned rows or block its threads.
static GENERATION: AtomicU64 = AtomicU64::new(0);
const SETTLE: Duration = Duration::from_millis(200);
const MAX_BURST: Duration = Duration::from_secs(2);

unsafe extern "system" fn changed<T>(_: *const c_void, _: *const T, _: MIB_NOTIFICATION_TYPE) {
    GENERATION.fetch_add(1, Ordering::Relaxed);
}

#[derive(Default)]
pub struct RouteWatch {
    handles: Vec<HANDLE>,
    observed: u64,
    burst: Option<(Instant, Instant)>,
}

impl RouteWatch {
    pub fn subscribe() -> Self {
        let mut watch = Self {
            observed: GENERATION.load(Ordering::Relaxed),
            handles: Vec::new(),
            burst: None,
        };
        let mut handle = null_mut();
        // SAFETY: callbacks have static lifetimes, ignore the null context,
        // and receive the row type required by each API. Register both families.
        unsafe {
            if NotifyRouteChange2(
                AF_UNSPEC,
                Some(changed::<MIB_IPFORWARD_ROW2>),
                null(),
                false,
                &mut handle,
            ) == NO_ERROR
            {
                watch.handles.push(handle);
            }
            if NotifyIpInterfaceChange(
                AF_UNSPEC,
                Some(changed::<MIB_IPINTERFACE_ROW>),
                null(),
                false,
                &mut handle,
            ) == NO_ERROR
            {
                watch.handles.push(handle);
            }
            if NotifyUnicastIpAddressChange(
                AF_UNSPEC,
                Some(changed::<MIB_UNICASTIPADDRESS_ROW>),
                null(),
                false,
                &mut handle,
            ) == NO_ERROR
            {
                watch.handles.push(handle);
            }
        }
        watch
    }

    pub fn due(&mut self, now: Instant, scheduled: bool) -> bool {
        self.observe(now, scheduled, GENERATION.load(Ordering::Relaxed))
    }

    fn observe(&mut self, now: Instant, scheduled: bool, generation: u64) -> bool {
        if generation != self.observed {
            self.observed = generation;
            self.burst.get_or_insert((now, now)).1 = now;
        }
        if scheduled
            || self.burst.is_some_and(|(first, last)| {
                now.duration_since(last) >= SETTLE || now.duration_since(first) >= MAX_BURST
            })
        {
            self.burst = None;
            return true;
        }
        false
    }
}

impl Drop for RouteWatch {
    fn drop(&mut self) {
        for handle in self.handles.drain(..) {
            // SAFETY: each successful registration owns one cancellation
            // handle. Cancellation runs on the controller, never a callback.
            unsafe { CancelMibChangeNotify2(handle) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bursts_coalesce_and_resume_consumes_pending_changes() {
        let mut watch = RouteWatch::default();
        let start = Instant::now();
        let at = |t| start + Duration::from_millis(t);
        assert!(!watch.observe(start, false, 0));
        assert!(!watch.observe(at(10), false, 1));
        assert!(!watch.observe(at(100), false, 9));
        assert!(!watch.observe(at(299), false, 9));
        assert!(watch.observe(at(300), false, 9));
        assert!(!watch.observe(at(500), false, 9));
        assert!(watch.observe(at(510), true, 10));
        assert!(!watch.observe(at(750), false, 10));
        assert!(watch.observe(at(5510), true, 10));
    }

    #[test]
    fn continuous_changes_cannot_postpone_checks_indefinitely() {
        let mut watch = RouteWatch::default();
        let start = Instant::now();
        for i in 0..=40 {
            let due = watch.observe(start + Duration::from_millis(i * 100), false, i + 1);
            assert_eq!(due, i == 20);
        }
        assert!(watch.observe(start + Duration::from_millis(4100), false, 42));
    }
}
