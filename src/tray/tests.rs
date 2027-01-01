use super::*;

#[test]
fn server_change_notice_reports_when_no_tray_icon_accepts_it() {
    let mut calls = 0;
    assert!(!send_notice(
        std::ptr::null_mut(),
        "Roxi 服务器已切换",
        "已手动切换服务器。",
        NIIF_INFO,
        |data| {
            calls += 1;
            assert_eq!(data.uFlags, NIF_INFO);
            assert_eq!(data.dwInfoFlags, NIIF_INFO | NIIF_RESPECT_QUIET_TIME);
            assert!(String::from_utf16_lossy(&data.szInfo).contains("手动切换"));
            false
        }
    ));
    assert_eq!(calls, 8);
}

#[test]
fn interrupted_session_sends_a_single_windows_warning() {
    use crate::{controller::Interruption, model::Capture};
    for (reason, keyword) in [
        (Interruption::Capture(Capture::System), "系统代理"),
        (Interruption::Capture(Capture::Tun), "TUN"),
        (Interruption::Core, "核心"),
        (Interruption::Safety, "安全"),
    ] {
        let mut calls = 0;
        let sent = send_warning(std::ptr::null_mut(), reason, false, |data| {
            calls += 1;
            assert_eq!(data.uFlags, NIF_INFO);
            assert_ne!(data.dwInfoFlags & NIIF_WARNING, 0);
            assert_eq!(data.szInfo.last(), Some(&0));
            let body = String::from_utf16_lossy(&data.szInfo);
            assert!(body.contains(keyword) && body.contains("启动"));
            data.uID == 2
        });
        assert!(sent);
        assert_eq!(calls, 2);
        assert!(!send_warning(std::ptr::null_mut(), reason, true, |data| {
            assert!(String::from_utf16_lossy(&data.szInfo).contains("修复网络"));
            false
        }));
    }
}

#[test]
fn tray_click_keeps_the_displayed_intent_until_dispatch() {
    let mut state = Snapshot::default();
    state.settings.server = Some(crate::model::parse_link("hy2://test@example.org").unwrap());
    let start = Display::for_state(&state).command;
    assert!(matches!(
        start.connection_action(&state),
        Some(Action::Connect)
    ));
    state.connecting = true;
    let cancel = Display::for_state(&state).command;
    assert!(matches!(
        cancel.connection_action(&state),
        Some(Action::Disconnect)
    ));
    assert!(start.connection_action(&state).is_none());
    state.connecting = false;
    assert!(cancel.connection_action(&state).is_none());
    state.connected = true;
    let stop = Display::for_state(&state).command;
    assert!(matches!(
        stop.connection_action(&state),
        Some(Action::Disconnect)
    ));
    assert!(start.connection_action(&state).is_none());
    state.connected = false;
    assert!(stop.connection_action(&state).is_none());
}

#[test]
fn tray_tracks_confirmation_cancellation_and_active_policy() {
    let mut state = Snapshot::default();
    assert!(!Display::for_state(&state).enabled);
    state.busy = true;
    state.connecting = true;
    assert!(Display::for_state(&state).enabled);
    assert_eq!(Display::for_state(&state).toggle, "取消连接");
    state.cancelling = true;
    let cancelling = Display::for_state(&state);
    assert!(cancelling.summary.starts_with("正在取消") && !cancelling.enabled);
    state.cancelling = false;
    state.confirmation = Some(crate::model::Confirmation {
        accept: "临时替换",
        note: "确认".into(),
    });
    assert!(!Display::for_state(&state).enabled);
    state.confirmation = None;
    state.connecting = false;
    state.connected = true;
    state.busy = false;
    let view = Display::for_state(&state);
    assert_eq!(view.toggle, "停止");
    assert!(view.enabled && view.summary.contains(state.settings.policy.label()));
    state.error = true;
    assert!(Display::for_state(&state).summary.starts_with("已连接"));
    state.error = false;
    state.node_health = Some(crate::model::NodeHealth::Failed);
    assert!(Display::for_state(&state).summary.contains("节点异常"));
}

#[test]
fn icon_has_transparent_and_antialiased_edges() {
    for n in [16, 20, 24, 32, 48, 64, 128, 256] {
        let pixels = rgba(n, true);
        assert_eq!(pixels.len(), (n * n * 4) as usize);
        let frame = pixels.as_chunks::<4>().0;
        for corner in [0, n - 1, n * (n - 1), n * n - 1] {
            assert_eq!(frame[corner as usize][3], 0);
        }
        assert!(frame.iter().any(|p| (1..240).contains(&p[3])));
        assert!(frame.iter().filter(|p| p[3] >= 240).count() > frame.len() / 2);
    }
}

#[test]
fn disconnected_tray_keeps_the_silhouette_and_mutes_the_colors() {
    let color = rgba(32, true);
    let muted = rgba(32, false);
    let mut chromatic = 0;
    for (on, off) in std::iter::zip(color.as_chunks::<4>().0, muted.as_chunks::<4>().0) {
        assert_eq!(on[3], off[3]);
        if on[3] == 0 {
            continue;
        }
        let spread = |p: &[u8]| p[..3].iter().max().unwrap() - p[..3].iter().min().unwrap();
        if spread(on) > 64 {
            chromatic += 1;
            assert!(spread(off) < spread(on) / 2);
        }
        assert!(off[0] > off[1] && off[2] > off[1]);
    }
    assert!(chromatic > 0);
}
