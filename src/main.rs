#![windows_subsystem = "windows"]
mod controller;
mod engine;
mod import;
mod installer;
#[cfg(test)]
mod live_tests;
mod maintenance;
mod mark;
mod model;
mod platform;
mod profile;
mod session;
mod soak;
mod storage;
mod traffic;
mod tray;
mod ui;
mod update;

use anyhow::{Context, Result, ensure};
use controller::{Event, Service};
use cpui::{App, AppControl, Window};
use model::{Action, Snapshot};
use std::{
    cell::Cell,
    env,
    ffi::OsString,
    path::PathBuf,
    rc::Rc,
    sync::mpsc::{self, Receiver},
    thread,
    time::Duration,
};
use windows_sys::Win32::{
    Foundation::HWND,
    UI::WindowsAndMessaging::{
        IsWindowVisible, MB_ICONERROR, MB_OK, MessageBoxW, SW_RESTORE, ShowWindow,
    },
};

fn message(text: &str) {
    let message: Vec<u16> = text.encode_utf16().chain(Some(0)).collect();
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            message.as_ptr(),
            windows_sys::w!("Roxi"),
            MB_OK | MB_ICONERROR,
        );
    }
}

// winit reapplies its own style when the tray restores the window. Leave
// resizing and minimizing intact and only update a re-enabled maximize box.
fn configure_window(ui: &cpui::Ui<'_>, icons: &mut Option<mark::WindowIcons>) -> HWND {
    use cpui::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        DeleteMenu, GWL_STYLE, GetSystemMenu, GetWindowLongW, MF_BYCOMMAND, SC_MAXIMIZE,
        SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SetWindowLongW,
        SetWindowPos, WS_MAXIMIZEBOX,
    };
    let Ok(RawWindowHandle::Win32(handle)) = ui.window_handle().map(|h| h.as_raw()) else {
        return std::ptr::null_mut();
    };
    let hwnd = handle.hwnd.get() as *mut _;
    // SAFETY: the handle belongs to this live window on the UI thread. The
    // menu belongs to the same window. The icons are owned by Desktop.
    unsafe {
        mark::WindowIcons::apply(icons, hwnd);
        let style = GetWindowLongW(hwnd, GWL_STYLE) as u32;
        if style & WS_MAXIMIZEBOX != 0 {
            SetWindowLongW(hwnd, GWL_STYLE, (style & !WS_MAXIMIZEBOX) as i32);
            // winit otherwise enables this command for any resizable window.
            DeleteMenu(GetSystemMenu(hwnd, 0), SC_MAXIMIZE, MF_BYCOMMAND);
            SetWindowPos(
                hwnd,
                std::ptr::null_mut(),
                0,
                0,
                0,
                0,
                SWP_FRAMECHANGED | SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER,
            );
        }
    }
    hwnd
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TrayCheck {
    Close,
    Reopen,
    Minimize,
    CloseMinimized,
    ReopenMinimized,
    AwaitDraw,
    VerifyRestored,
    Passed,
}

struct Desktop {
    dir: PathBuf,
    state: Snapshot,
    resume_login: Option<bool>,
    refresh_startup_pending: bool,
    view: ui::UiState,
    worker: Option<Service>,
    tray: Option<tray::Tray>,
    hwnd: HWND,
    icons: Option<mark::WindowIcons>,
    clicks: Option<Receiver<tray::Command>>,
    waker: Option<cpui::Waker>,
    hide: bool,
    quitting: bool,
    smoke: Option<Rc<Cell<TrayCheck>>>,
}
impl App for Desktop {
    fn ui(&mut self, ui: &mut cpui::Ui<'_>) {
        self.hwnd = configure_window(ui, &mut self.icons);
        let Some(service) = &self.worker else { return };
        let mut action = None;
        self.view.draw(ui, &self.state, &mut |a| action = Some(a));
        // The second tray restore must actually draw again before the test exits.
        if let Some(stage) = &self.smoke
            && stage.get() == TrayCheck::AwaitDraw
        {
            stage.set(TrayCheck::VerifyRestored);
        }
        if let Some(action) = action
            && self.smoke.is_none()
        {
            service.dispatch(&mut self.state, action);
            if self.state.cancelling
                && let Some(waker) = &self.waker
            {
                waker.wake();
            }
        }
    }
    fn close_requested(&mut self, _window: Window) -> bool {
        if self.tray.is_none() {
            if let Some(service) = &self.worker {
                service.send(Action::Quit);
            }
            return false;
        }
        self.hide = true;
        if let Some(waker) = &self.waker {
            waker.wake();
        }
        false
    }
    fn update(&mut self, app: &mut AppControl<'_>) {
        let mut show = false;
        if self.worker.is_none() {
            let (tx, rx) = mpsc::channel();
            self.waker = Some(app.waker());
            self.clicks = Some(rx);
            match tray::Tray::new(app.waker(), tx) {
                Ok(tray) => self.tray = Some(tray),
                Err(_) => {
                    self.state.message = "托盘不可用。关闭窗口会断开并退出。".into();
                    self.state.error = true;
                    show = true;
                }
            }
            let service = Service::spawn(
                self.dir.clone(),
                self.state.clone(),
                app.waker(),
                self.smoke.is_none(),
            );
            if let Some(login) = self.resume_login.take() {
                self.state.connecting = true;
                self.state.busy = true;
                service.send(Action::Resume { login });
            }
            self.worker = Some(service);
            if self.smoke.is_some() {
                let waker = app.waker();
                thread::spawn(move || {
                    for _ in 0..12 {
                        thread::sleep(Duration::from_millis(210));
                        waker.wake();
                    }
                });
            }
        }
        if self.hide {
            app.hide_window(Window::MAIN);
            self.hide = false;
        }
        let service = self.worker.as_ref().unwrap();
        let mut interruption = None;
        for event in service.events.try_iter() {
            match event {
                Event::State(mut s) => {
                    refresh_startup(
                        &mut self.refresh_startup_pending,
                        &mut s,
                        platform::refresh_autostart,
                    );
                    // A queued ping update must not re-enable a pending cancel.
                    s.cancelling = self.state.cancelling && s.connecting;
                    self.state = *s;
                }
                Event::Interrupted(cause) => {
                    self.view.connection_event();
                    interruption = Some(cause);
                }
                Event::ServerChanged { automatic } => {
                    self.view.connection_event();
                    if !self.quitting
                        && !self
                            .tray
                            .as_ref()
                            .is_some_and(|tray| tray.server_changed(automatic))
                    {
                        show = true;
                    }
                }
                Event::Show => {
                    self.quitting = false;
                    show = true;
                }
                Event::Exit => {
                    if self.state.recovery && self.state.error {
                        message(&self.state.message);
                    }
                    app.quit();
                    return;
                }
            }
        }
        for command in self.clicks.as_ref().unwrap().try_iter() {
            if self.smoke.is_some() {
                continue;
            }
            match command {
                tray::Command::Show => show = true,
                tray::Command::Connect | tray::Command::Disconnect => {
                    if let Some(action) = command.connection_action(&self.state) {
                        self.view.connection_event();
                        service.dispatch(&mut self.state, action);
                    }
                }
                tray::Command::Quit => {
                    self.quitting = true;
                    service.send(Action::Quit);
                }
            }
        }
        if let Some(tray) = &mut self.tray {
            tray.refresh(&self.state);
        }
        if let Some(cause) = interruption
            && !self.quitting
            && !self.state.connected
            && !self.state.connecting
            && !self
                .tray
                .as_ref()
                .is_some_and(|tray| tray.warn(cause, self.state.recovery))
        {
            // If Explorer lost the tray icon, keep the reason visible.
            show = true;
        }
        if let Some(stage) = &self.smoke {
            use TrayCheck::*;
            // Exercise close-to-tray both normally and from a minimized taskbar
            // window. CPUI's visibility flag alone does not prove Windows showed it.
            let visible = app.is_window_visible(Window::MAIN);
            let minimized = app.is_window_minimized(Window::MAIN);
            // SAFETY: the main window stays alive on this thread until quit.
            let shown = !self.hwnd.is_null() && unsafe { IsWindowVisible(self.hwnd) != 0 };
            let restored = visible && shown && !minimized;
            match stage.get() {
                Close if self.tray.is_some() && restored => {
                    app.request_close(Window::MAIN);
                    stage.set(Reopen);
                }
                Reopen if !visible && !shown => {
                    show = true;
                    stage.set(Minimize);
                }
                Minimize if restored => {
                    app.minimize_window(Window::MAIN);
                    stage.set(CloseMinimized);
                }
                CloseMinimized if shown && minimized => {
                    app.request_close(Window::MAIN);
                    stage.set(ReopenMinimized);
                }
                ReopenMinimized if !visible && !shown => {
                    show = true;
                    stage.set(AwaitDraw);
                }
                VerifyRestored if restored => {
                    stage.set(Passed);
                    service.send(Action::Quit);
                }
                _ => {}
            }
        }
        if show && !self.quitting {
            // CPUI waits for a frame before showing a hidden window, but skips
            // frames while minimized. Restore first after a taskbar close.
            if !self.hwnd.is_null() && app.is_window_minimized(Window::MAIN) {
                // SAFETY: Desktop owns one main window on this thread until quit.
                unsafe { ShowWindow(self.hwnd, SW_RESTORE) };
            }
            app.focus_window(Window::MAIN);
        }
        service.visibility(
            !app.is_window_visible(Window::MAIN) || app.is_window_minimized(Window::MAIN),
        );
    }
}

fn ordinary_resume(args: &[OsString]) -> Option<bool> {
    match args {
        [] => Some(false),
        [arg] if arg == "--startup" => Some(true),
        [arg] if arg == "--update-restored" => Some(false),
        _ => None,
    }
}

fn needs_startup_refresh(state: &Snapshot, source: Option<bool>, verified_admin: bool) -> bool {
    // The verified child of a user-requested repair has no resume intent.
    // Recover its pending portable-upgrade check only while a journal remains.
    state.settings.autostart
        && if verified_admin {
            state.admin && state.recovery && source != Some(true)
        } else {
            source == Some(false)
        }
}

fn refresh_startup(pending: &mut bool, state: &mut Snapshot, refresh: impl FnOnce() -> Result<()>) {
    // A portable upgrade can be the first launch after a crash. Keep the
    // retarget request until manual repair or automatic recovery completes.
    if !state.recovery
        && std::mem::take(pending)
        && state.settings.autostart
        && let Err(e) = refresh()
    {
        let message = format!("无法更新开机启动路径。{e}");
        if state.error && !state.message.is_empty() {
            state.message.push_str(&format!("。{message}"));
        } else {
            state.message = message;
        }
        state.error = true;
    }
}

// Both old and new updaters run --self-test before and after replacing files.
// Render a real frame without starting a desktop event loop or a second tray.
fn check_offscreen(state: Snapshot) -> Result<()> {
    struct Preview {
        state: Snapshot,
        view: ui::UiState,
    }
    impl App for Preview {
        fn ui(&mut self, ui: &mut cpui::Ui<'_>) {
            self.view.draw(ui, &self.state, &mut |_| {});
        }
    }
    let mut preview = Preview {
        state,
        view: ui::UiState::default(),
    };
    let mut context = cpui::Context::new(ui::themes().0);
    context.set_locale(cpui::Locale::zh_cn());
    let mut target = cpui::Offscreen::new(ui::WINDOW_WIDTH as f32, ui::WINDOW_HEIGHT as f32, 1.)?;
    ensure!(
        context.frame(&mut target, &mut preview).drawn,
        "首页绘制失败"
    );
    Ok(())
}

fn run(smoke: bool) -> Result<()> {
    if update::handle_helper()? || installer::dispatch()? {
        return Ok(());
    }
    let args = env::args_os().skip(1).collect::<Vec<_>>();
    let elevated = args.iter().any(|arg| {
        arg == "--elevated" || arg == "--elevated-startup" || arg == "--elevated-manual"
    });
    let source = if elevated {
        platform::acknowledge_admin()?
    } else {
        ordinary_resume(&args)
    };
    let isolated = if smoke {
        Some(tempfile::tempdir()?)
    } else {
        None
    };
    let local = if let Some(tmp) = &isolated {
        tmp.path().to_path_buf()
    } else {
        PathBuf::from(env::var_os("LOCALAPPDATA").context("当前用户缺少本地应用目录")?)
    };
    let Some(profile) = profile::open(&local, elevated, source == Some(true))? else {
        return Ok(());
    };
    let dir = profile.dir.clone();
    let mut state = controller::initial(&dir)?;
    if matches!(args.as_slice(), [flag] if flag == "--update-restored") && !state.error {
        state.message = "更新失败，已回退到原版本".into();
        state.error = true;
    }
    if !smoke && state.settings.autostart && matches!(platform::autostart_registered(), Ok(false)) {
        state.settings.autostart = false;
    }
    let resume_login = source.filter(|&login| {
        !smoke
            && state.should_resume(login)
            && (!elevated || (state.admin && state.settings.capture == model::Capture::Tun))
    });
    let mut refresh_startup_pending = !smoke && needs_startup_refresh(&state, source, elevated);
    refresh_startup(
        &mut refresh_startup_pending,
        &mut state,
        platform::refresh_autostart,
    );
    if smoke {
        let server = model::Server {
            host: "127.0.0.1".into(),
            password: uuid::Uuid::new_v4().to_string(),
            ..Default::default()
        };
        let test = model::Settings {
            server: Some(server),
            ..Default::default()
        };
        let mut core = engine::Core::start(&dir, &test)?;
        let _ = core.stats()?;
        core.stop();
        ensure!(!core.alive(), "核心仍在运行");
        // The release build separately exercises native close/minimize/restore.
        if !args.iter().any(|arg| arg == "--test-tray") {
            return check_offscreen(state);
        }
    }
    let (light, dark) = ui::themes();
    let options = cpui::Options::new("Roxi")
        .decorations(false)
        .size(ui::WINDOW_WIDTH, ui::WINDOW_HEIGHT)
        .min_size(640, 480)
        .locale(cpui::Locale::zh_cn())
        .themes(light, dark);
    let status = smoke.then(|| Rc::new(Cell::new(TrayCheck::Close)));
    let desktop = Desktop {
        dir,
        state,
        resume_login,
        refresh_startup_pending,
        view: ui::UiState::default(),
        worker: None,
        tray: None,
        hwnd: std::ptr::null_mut(),
        icons: None,
        clicks: None,
        waker: None,
        hide: false,
        quitting: false,
        smoke: status.clone(),
    };
    cpui::run(options, desktop).map_err(|e| anyhow::anyhow!("无法启动窗口。{e}"))?;
    if let Some(stage) = status {
        ensure!(stage.get() == TrayCheck::Passed, "托盘回归未通过");
    }
    Ok(())
}
fn main() -> std::process::ExitCode {
    let args = env::args_os().skip(1).collect::<Vec<_>>();
    if args.iter().any(|arg| arg == "--proxy-guard") {
        return if args.len() == 1 && platform::run_proxy_guard().is_ok() {
            std::process::ExitCode::SUCCESS
        } else {
            std::process::ExitCode::FAILURE
        };
    }
    if args.iter().any(|arg| arg == "--soak-test") {
        return match soak::duration(&args).and_then(soak::run) {
            Ok(()) => std::process::ExitCode::SUCCESS,
            Err(_) => std::process::ExitCode::FAILURE,
        };
    }
    let smoke = args.iter().any(|s| s == "--self-test");
    match run(smoke) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            if !smoke && !env::args_os().any(|s| s == "--verify-setup") {
                message(&e.to_string());
            }
            std::process::ExitCode::FAILURE
        }
    }
}

#[test]
fn startup_retarget_survives_admin_restart_for_tun_repair() {
    let mut state = Snapshot::default();
    state.settings.capture = model::Capture::Tun;
    state.settings.autostart = true;
    state.recovery = true;
    let mut parent = needs_startup_refresh(&state, ordinary_resume(&[]), false);
    refresh_startup(&mut parent, &mut state, || {
        panic!("parent cannot repair yet")
    });
    assert!(parent);
    assert!(!needs_startup_refresh(&state, None, false));
    assert!(!needs_startup_refresh(&state, None, true));
    state.admin = true;
    assert!(!needs_startup_refresh(&state, Some(true), true));
    // A verified plain elevation has no auto-connect intent.
    let mut child = needs_startup_refresh(&state, None, true);
    refresh_startup(&mut child, &mut state, || panic!("repair still pending"));
    state.recovery = false;
    let mut refreshed = false;
    refresh_startup(&mut child, &mut state, || {
        refreshed = true;
        Ok(())
    });
    assert!(refreshed && !child);
    assert!(!needs_startup_refresh(&state, None, true));
}

#[test]
fn startup_retarget_waits_for_recovery_and_only_runs_once() {
    let mut state = Snapshot::default();
    state.settings.autostart = true;
    state.recovery = true;
    let mut pending = true;
    let mut command = r#""C:\old\routex.exe" --startup"#;
    refresh_startup(&mut pending, &mut state, || panic!("before repair"));
    refresh_startup(&mut pending, &mut state, || panic!("repair failed"));
    state.recovery = false;
    refresh_startup(&mut pending, &mut state, || {
        command = r#""C:\new\Roxi.exe" --startup"#;
        Ok(())
    });
    assert_eq!(command, r#""C:\new\Roxi.exe" --startup"#);
    refresh_startup(&mut pending, &mut state, || panic!("already retargeted"));
}

#[test]
fn ordinary_resume_accepts_only_known_launch_modes() {
    assert_eq!(ordinary_resume(&["--update-restored".into()]), Some(false));
    assert_eq!(ordinary_resume(&[]), Some(false));
    assert_eq!(ordinary_resume(&["--startup".into()]), Some(true));
    for arg in [
        "--self-test",
        "--test-tray",
        "--unknown",
        "--elevated",
        "--elevated-startup",
        "--elevated-manual",
    ] {
        assert_eq!(ordinary_resume(&[arg.into()]), None);
        assert_eq!(ordinary_resume(&["--startup".into(), arg.into()]), None);
    }
    assert_eq!(
        ordinary_resume(&["--startup".into(), "--startup".into()]),
        None
    );
}
