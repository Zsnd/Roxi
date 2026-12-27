//! Isolated endurance test. Never open a profile, apply system settings or
//! dispatch user commands from this process.
use super::*;
use std::{
    sync::{Arc, atomic::Ordering},
    time::Instant,
};

#[test]
fn only_an_explicit_bounded_test_duration_is_allowed() {
    for args in [
        vec!["--soak-test", "0"],
        vec!["--soak-test", "-1"],
        vec!["--soak-test", "86401"],
        vec!["--startup", "--soak-test", "5"],
        vec!["--soak-test"],
    ] {
        assert!(duration(&args.into_iter().map(OsString::from).collect::<Vec<_>>()).is_err());
    }
    assert_eq!(
        duration(&["--soak-test".into(), "28800".into()]).unwrap(),
        Duration::from_secs(28800)
    );
}

pub fn duration(args: &[OsString]) -> Result<Duration> {
    let [flag, seconds] = args else {
        anyhow::bail!("invalid arguments")
    };
    let seconds = seconds
        .to_str()
        .context("invalid duration")?
        .parse::<u64>()?;
    ensure!(
        flag == "--soak-test" && (1..=86400).contains(&seconds),
        "invalid duration"
    );
    Ok(Duration::from_secs(seconds))
}

struct Monitor {
    state: Snapshot,
    view: ui::UiState,
    tracker: traffic::Tracker,
    core: engine::Core,
    timer: Option<mpsc::Sender<()>>,
    last: Instant,
    until: Instant,
    passed: Arc<std::sync::atomic::AtomicBool>,
}

impl App for Monitor {
    fn ui(&mut self, ui: &mut cpui::Ui<'_>) {
        self.view.draw(ui, &self.state, &mut |_| {});
    }
    fn update(&mut self, app: &mut AppControl<'_>) {
        if self.timer.is_none() {
            app.hide_window(Window::MAIN);
            let (tx, rx) = mpsc::channel();
            self.timer = Some(tx);
            let wake = app.waker();
            thread::spawn(move || {
                while let Err(mpsc::RecvTimeoutError::Timeout) =
                    rx.recv_timeout(Duration::from_secs(1))
                {
                    wake.wake();
                }
            });
        }
        let now = Instant::now();
        let elapsed = now.duration_since(self.last);
        if elapsed < Duration::from_millis(500) && now < self.until {
            return;
        }
        let Ok((up, down, items)) = self.core.stats() else {
            app.quit();
            return;
        };
        if !self.core.alive() {
            app.quit();
            return;
        }
        self.tracker
            .observe(up, down, items, &mut self.state.recent);
        self.tracker.report(&mut self.state.traffic, elapsed);
        self.last = now;
        if now >= self.until {
            self.core.stop();
            self.passed.store(true, Ordering::Release);
            app.quit();
        }
    }
}

pub fn run(duration: Duration) -> Result<()> {
    let dir = tempfile::tempdir()?;
    let settings = model::Settings {
        capture: model::Capture::System,
        server: Some(model::Server {
            host: "127.0.0.1".into(),
            password: uuid::Uuid::new_v4().to_string(),
            ..Default::default()
        }),
        ..Default::default()
    };
    // Core::start binds the two loopback sockets only. Never construct Session,
    // whose activation would take ownership of the user's system proxy.
    let mut core = engine::Core::start(dir.path(), &settings)?;
    core.stats()?;
    ensure!(core.alive(), "core failed");
    let passed = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let last = Instant::now();
    let monitor = Monitor {
        state: Snapshot {
            settings,
            ..Default::default()
        },
        view: Default::default(),
        tracker: Default::default(),
        core,
        timer: None,
        last,
        until: last + duration,
        passed: passed.clone(),
    };
    let (light, dark) = ui::themes();
    let options = cpui::Options::new("Roxi · Stability")
        .size(640, 640)
        .locale(cpui::Locale::zh_cn())
        .themes(light, dark);
    cpui::run(options, monitor).map_err(|_| anyhow::anyhow!("window stopped"))?;
    ensure!(passed.load(Ordering::Acquire), "test interrupted");
    Ok(())
}
