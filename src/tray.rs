//! The tray lives on CPUI's event-loop thread. Callbacks only enqueue actions,
//! so Windows can finish dispatching its menu messages before the UI changes.
use crate::{
    controller::Interruption,
    model::{Action, Capture, Snapshot},
};
use anyhow::{Context, Result};
use cpui::Waker;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc::Sender,
};
use tray_icon::{
    Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent,
    menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem},
};
use windows_sys::Win32::{
    Foundation::HWND,
    UI::Shell::{
        NIF_INFO, NIIF_INFO, NIIF_RESPECT_QUIET_TIME, NIIF_WARNING, NIM_MODIFY, NOTIFYICONDATAW,
        Shell_NotifyIconW,
    },
};

fn send_warning(
    window: HWND,
    cause: Interruption,
    recovery: bool,
    send: impl FnMut(&NOTIFYICONDATAW) -> bool,
) -> bool {
    // Only fixed, local text is safe on the Windows lock screen.
    let reason = match cause {
        Interruption::Core => "代理核心意外退出。",
        Interruption::Capture(Capture::System) => "系统代理设置已变化或无法核实。",
        Interruption::Capture(Capture::Tun) => "无法确认 TUN 网卡或路由仍由 Roxi 接管。",
        Interruption::Safety => "网络安全检查未通过。",
    };
    let action = if recovery {
        "请从托盘打开 Roxi，按提示修复网络。"
    } else {
        "请从托盘打开 Roxi，检查后重新启动代理。"
    };
    send_notice(
        window,
        "Roxi 已停止接管",
        &format!("{reason}{action}"),
        NIIF_WARNING,
        send,
    )
}

fn send_notice(
    window: HWND,
    title: &str,
    body: &str,
    kind: u32,
    mut send: impl FnMut(&NOTIFYICONDATAW) -> bool,
) -> bool {
    let mut data = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: window,
        uFlags: NIF_INFO,
        dwInfoFlags: kind | NIIF_RESPECT_QUIET_TIME,
        ..Default::default()
    };
    for (dst, c) in data.szInfoTitle.iter_mut().zip(title.encode_utf16()) {
        *dst = c;
    }
    for (dst, c) in data.szInfo.iter_mut().zip(body.encode_utf16()) {
        *dst = c;
    }
    // tray-icon 0.21 assigns a private Win32 counter (2 for our single
    // icon). NIM_MODIFY cannot add icons or target another window. Stop
    // at the first accepted ID and fall back to the UI if none matched.
    (1..=8).any(|id| {
        data.uID = id;
        send(&data)
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    Show,
    Connect,
    Disconnect,
    Quit,
}

impl Command {
    pub fn connection_action(self, state: &Snapshot) -> Option<Action> {
        let current = Display::for_state(state);
        if !current.enabled || current.command != self {
            return None;
        }
        match self {
            Self::Connect => Some(Action::Connect),
            Self::Disconnect => Some(Action::Disconnect),
            _ => None,
        }
    }
}

pub struct Tray {
    icon: TrayIcon,
    status: MenuItem,
    toggle: MenuItem,
    disconnect: Arc<AtomicBool>,
    displayed: Option<Display>,
}

#[derive(PartialEq, Eq)]
struct Display {
    summary: String,
    toggle: &'static str,
    command: Command,
    enabled: bool,
    connected: bool,
}

impl Display {
    fn for_state(s: &Snapshot) -> Self {
        let waiting = s.confirmation.is_some();
        let headline = if waiting {
            "等待确认"
        } else if s.cancelling {
            "正在取消"
        } else if s.connecting {
            "正在连接"
        } else if s.connected {
            if s.node_unhealthy() {
                "节点异常，将重试"
            } else {
                "已连接"
            }
        } else if s.recovery {
            "需要修复网络"
        } else {
            "未连接"
        };
        let summary = format!(
            "{headline}  ·  {}  ·  {}",
            s.settings.capture.label(),
            s.settings.policy.label()
        );
        Self {
            summary,
            command: if s.connected || s.connecting {
                Command::Disconnect
            } else {
                Command::Connect
            },
            toggle: if s.connecting {
                "取消连接"
            } else if s.connected {
                "停止"
            } else {
                "启动"
            },
            enabled: !waiting
                && !s.cancelling
                && (s.connecting || !s.busy)
                && (s.connected || s.connecting || (!s.recovery && s.settings.server.is_some())),
            connected: s.connected,
        }
    }
}

fn icon(connected: bool) -> Result<Icon> {
    Icon::from_rgba(rgba(32, connected), 32, 32).context("无法创建托盘图标")
}

impl Tray {
    pub fn warn(&self, cause: Interruption, recovery: bool) -> bool {
        send_warning(self.icon.window_handle(), cause, recovery, |data| {
            // SAFETY: the tray owns this window and both UTF-16 buffers
            // are zero-terminated and live throughout the synchronous call.
            unsafe { Shell_NotifyIconW(NIM_MODIFY, data) != 0 }
        })
    }

    pub fn server_changed(&self, automatic: bool) -> bool {
        let body = if automatic {
            "当前服务器不可用，已自动切换到备用服务器。"
        } else {
            "已手动切换服务器。"
        };
        send_notice(
            self.icon.window_handle(),
            "Roxi 服务器已切换",
            body,
            NIIF_INFO,
            |data| {
                // SAFETY: the tray and the fixed UTF-16 buffers live through this call.
                unsafe { Shell_NotifyIconW(NIM_MODIFY, data) != 0 }
            },
        )
    }

    pub fn new(waker: Waker, sender: Sender<Command>) -> Result<Self> {
        let status = MenuItem::new("未连接", false, None);
        let show = MenuItem::new("打开 Roxi", true, None);
        let toggle = MenuItem::new("启动", false, None);
        let quit = MenuItem::new("退出 Roxi", true, None);
        let menu = Menu::with_items(&[
            &status,
            &PredefinedMenuItem::separator(),
            &show,
            &toggle,
            &PredefinedMenuItem::separator(),
            &quit,
        ])
        .context("无法创建托盘菜单")?;
        let icon = TrayIconBuilder::new()
            .with_icon(icon(false)?)
            .with_tooltip("Roxi · 未连接")
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .build()
            .context("无法加入 Windows 通知区域")?;
        let dispatch = move |action| {
            if sender.send(action).is_ok() {
                waker.wake();
            }
        };
        let click = dispatch.clone();
        let id = icon.id().clone();
        TrayIconEvent::set_event_handler(Some(move |event: TrayIconEvent| {
            if let TrayIconEvent::Click {
                id: target,
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
                && target == id
            {
                click(Command::Show);
            }
        }));
        // Capture the displayed action in the native callback. The event loop
        // can receive a newer connection state before draining this click.
        let disconnect = Arc::new(AtomicBool::new(false));
        let displayed = disconnect.clone();
        let toggle_id = toggle.id().clone();
        let commands = [
            (show.id().clone(), Command::Show),
            (quit.id().clone(), Command::Quit),
        ];
        MenuEvent::set_event_handler(Some(move |event: MenuEvent| {
            if event.id() == &toggle_id {
                dispatch(if displayed.load(Ordering::Acquire) {
                    Command::Disconnect
                } else {
                    Command::Connect
                });
            } else if let Some((_, command)) = commands.iter().find(|(id, _)| id == event.id()) {
                dispatch(*command);
            }
        }));
        Ok(Self {
            icon,
            status,
            toggle,
            disconnect,
            displayed: None,
        })
    }

    pub fn refresh(&mut self, state: &Snapshot) {
        let next = Display::for_state(state);
        if self.displayed.as_ref() == Some(&next) {
            return;
        }
        if self.displayed.as_ref().is_some_and(|v| v.connected) != next.connected
            && let Ok(image) = icon(next.connected)
        {
            let _ = self.icon.set_icon(Some(image));
        }
        self.status.set_text(&next.summary);
        self.toggle.set_text(next.toggle);
        self.disconnect
            .store(next.command == Command::Disconnect, Ordering::Release);
        self.toggle.set_enabled(next.enabled);
        let _ = self
            .icon
            .set_tooltip(Some(format!("Roxi · {}", next.summary)));
        self.displayed = Some(next);
    }
}

pub use crate::mark::rgba;

#[cfg(test)]
mod tests;
