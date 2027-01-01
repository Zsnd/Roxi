//! The APK's four landscapes are arranged vertically. Use the same crop for
//! every state so that only the fox changes when the connection changes.
use super::*;
use cpui::{Bitmap, FillRule, Font, Gradient, Painter, Path, Rect};
use std::sync::LazyLock;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Pose {
    Rest,
    Alert,
    Welcome,
    Inspect,
}

const WIDTH: u32 = 672;
const HEIGHT: u32 = 359;
const X: usize = 338;
static SCENES: LazyLock<[Bitmap; 4]> = LazyLock::new(|| {
    let atlas = Bitmap::from_png(include_bytes!(
        "../../android/app/src/main/res/drawable-nodpi/roxi_scenes.png"
    ))
    .expect("Roxi scene atlas");
    let (width, height) = atlas.size();
    assert_eq!((width, height), (1086, 1448));
    std::array::from_fn(|strip| {
        let mut pixels = Vec::with_capacity((WIDTH * HEIGHT * 4) as usize);
        for row in atlas
            .rgba()
            .chunks_exact(4 * width as usize)
            .skip(strip * (height as usize / 4))
            .take(HEIGHT as usize)
        {
            pixels.extend_from_slice(&row[X * 4..(X + WIDTH as usize) * 4]);
        }
        Bitmap::from_rgba(WIDTH, HEIGHT, pixels).expect("Roxi landscape")
    })
});

struct Status {
    heading: &'static str,
    detail: &'static str,
    pose: Pose,
}

fn status(state: &Snapshot, page: Page) -> Status {
    use Pose::*;
    let (heading, detail, mut pose) = match () {
        _ if state.cancelling => ("正在取消", "正在断开连接", Inspect),
        _ if state.connecting => ("正在连接", "正在验证服务器", Inspect),
        _ if state.connected && state.settings.policy == Policy::Direct => {
            ("全部直连", "使用当前网络", Rest)
        }
        _ if state.connected && state.node_unhealthy() => ("连接异常", "正在重试", Alert),
        _ if state.connected && state.node_health == Some(NodeHealth::CurrentOnly) => {
            ("已连接", "当前可用，新建连接失败", Alert)
        }
        _ if state.connected && matches!(state.node_health, Some(NodeHealth::Reconnected(_))) => {
            ("已连接", "已自动重连", Rest)
        }
        _ if state.connected && state.node_health.is_none() => ("已连接", "等待检测结果", Rest),
        _ if state.connected => ("已连接", "服务器可用", Rest),
        _ if state.recovery => ("需要修复", "代理已停止", Alert),
        _ if state.repair_only => ("配置异常", "请从备份恢复", Alert),
        _ if page == Page::Import || state.confirmation.is_some() => {
            ("未连接", "等待确认", Welcome)
        }
        _ if state.settings.server.is_none() => ("欢迎使用", "先添加一台服务器", Welcome),
        _ => ("未连接", "请开启代理", Welcome),
    };
    if state.diagnosing || matches!(page, Page::Trouble | Page::Diagnostics) {
        pose = Inspect;
    }
    Status {
        heading,
        detail,
        pose,
    }
}

fn cloud(p: &mut Painter<'_>, x: f32, y: f32, w: f32, alpha: f32) {
    let mut path = Path::new();
    path.move_to(x, y)
        .quad_to(x + w * 0.18, y - 2., x + w * 0.28, y - w * 0.08)
        .quad_to(x + w * 0.4, y - w * 0.1, x + w * 0.46, y - w * 0.06)
        .quad_to(x + w * 0.61, y - w * 0.25, x + w * 0.77, y - w * 0.1)
        .quad_to(x + w * 0.93, y - w * 0.1, x + w, y - 1.)
        .close();
    p.fill_path(&path, FillRule::NonZero, Color::hex(0xfff6ff).alpha(alpha));
}

// Vector wordmark at the same logical size at every Windows scale factor.
fn wordmark(ui: &mut Ui<'_>) {
    ui.canvas(98, 40)
        .pointer_events_none()
        .aria_label("Roxi")
        .paint(|p| {
            let ink = if p.theme().is_dark() {
                p.theme().foreground
            } else {
                Color::hex(0x190b33)
            };
            let mut logo = Path::new();
            logo.move_to(2., 38.)
                .line_to(2., 4.)
                .line_to(17., 4.)
                .cubic_to(26., 4., 31., 8., 31., 15.)
                .quad_to(31., 23., 24., 26.)
                .line_to(32., 38.)
                .line_to(21., 38.)
                .line_to(14., 27.)
                .line_to(12., 27.)
                .line_to(12., 38.)
                .close()
                .move_to(12., 12.)
                .line_to(17., 12.)
                .cubic_to(22., 12., 22., 20., 17., 20.)
                .line_to(12., 20.)
                .close();
            logo.rounded_rect(Rect::new(31., 13., 27., 25.), 12.5)
                .rounded_rect(Rect::new(40., 20., 9., 11.), 4.5);
            logo.move_to(56., 14.)
                .line_to(67., 14.)
                .line_to(69.5, 19.)
                .line_to(72.5, 14.)
                .line_to(83., 14.)
                .line_to(75., 25.5)
                .line_to(83., 38.)
                .line_to(72.5, 38.)
                .line_to(69.5, 32.5)
                .line_to(66.5, 38.)
                .line_to(56., 38.)
                .line_to(64., 25.5)
                .close();
            p.fill_path(&logo, FillRule::EvenOdd, ink);
            p.rect(Rect::new(84., 14., 9.5, 24.), ink);
            p.rounded(Rect::new(83.5, 1., 10.5, 10.5), 5.25, p.theme().accent);
        });
}

fn landscape(ui: &mut Ui<'_>, pose: Pose, w: f32, h: f32) {
    let dark = ui.theme().is_dark();
    let art_h = w * HEIGHT as f32 / WIDTH as f32;
    let sky = (h - art_h).max(0.);
    let (top, mid, edge) = if dark {
        (0x251b42, 0x31274c, 0x393052)
    } else {
        (0xeee5ff, 0xeae0ff, 0xf4edfd)
    };
    ui.column().w(w).h(h).gap(0).children(|ui| {
        ui.column()
            .w(w)
            .h(sky)
            .bg_gradient(
                Gradient::linear(180., Color::hex(top), Color::hex(edge)).via(Color::hex(mid)),
            )
            .children(|ui| {
                ui.canvas(w, sky).pointer_events_none().paint(|p| {
                    for (x, y, s, o) in [
                        (0.74, 0.23, 0.35, 0.54),
                        (0.60, 0.41, 0.2, 0.47),
                        (0.72, 0.72, 0.33, 0.48),
                        (-0.1, 0.87, 0.32, 0.4),
                        (0.41, 0.92, 0.19, 0.3),
                    ] {
                        cloud(p, x * w, y * sky, s * w, if dark { 0.06 } else { o });
                    }
                });
            });
        ui.stack().w(w).h(art_h).children(|ui| {
            ui.image(&SCENES[pose as usize])
                .size(w, art_h)
                .alt("小狐狸 Roxi");
            if dark {
                ui.column()
                    .fill()
                    .bg_gradient(
                        Gradient::linear(180., Color::hex(edge), Color::hex(0x211934).alpha(0.35))
                            .via(Color::hex(0x211934).alpha(0.23))
                            .via_at(0.33),
                    )
                    .children(|_| {});
            }
        });
    });
}

fn power(
    ui: &mut Ui<'_>,
    state: &Snapshot,
    send: &mut dyn FnMut(Action),
    width: f32,
    unsaved: bool,
) {
    let on = state.connected || state.connecting;
    let locked = state.cancelling
        || (!on
            && (unsaved
                || state.busy
                || state.recovery
                || state.repair_only
                || state.settings.server.is_none()));
    let name = if state.connecting {
        "取消连接"
    } else if on {
        "停止"
    } else {
        "启动"
    };
    let label = if state.cancelling {
        "正在取消"
    } else if state.connecting {
        "取消连接"
    } else if on {
        "代理已开启"
    } else if unsaved {
        "请先保存"
    } else {
        "代理已关闭"
    };
    let paint = |p: &mut Painter<'_>| {
        let t = *p.theme();
        let mut color = if on { t.accent } else { Color::hex(0xa8a2b7) };
        if !locked && p.response().hovered() {
            color = if on {
                t.accent_hover
            } else {
                t.muted_foreground
            };
        }
        p.rounded(Rect::new(0., 5., 54., 30.), 15., color);
        p.rounded(
            Rect::new(if on { 27.5 } else { 4.5 }, 9., 22., 22.),
            11.,
            Color::hex(0xffffff),
        );
        let font = ((width - 68.) / label.chars().count() as f32).clamp(10., 18.5);
        p.text(
            Font::ui(font).bold(),
            (68., 20. - font * 0.65),
            label,
            t.foreground,
        );
    };
    if locked {
        let description = if state.cancelling {
            "正在取消连接，请稍候"
        } else if unsaved {
            "代理已关闭，请先保存修改"
        } else if state.recovery {
            "代理已关闭，请先恢复网络"
        } else if state.repair_only {
            "代理已关闭，请先恢复配置"
        } else {
            "代理已关闭，请等待当前操作完成"
        };
        ui.column().disabled(true).children(|ui| {
            ui.canvas(width, 40)
                .aria_role(cpui::accesskit::Role::Button)
                .aria_label(name)
                .aria_description(description)
                .pointer_events_none()
                .paint(paint);
        });
    } else if action(ui, width, 40., name, paint) {
        send(if on {
            Action::Disconnect
        } else {
            Action::Connect
        });
    }
}

impl UiState {
    pub(super) fn status_pane(
        &self,
        ui: &mut Ui<'_>,
        state: &Snapshot,
        send: &mut dyn FnMut(Action),
        width: f32,
        height: f32,
    ) {
        let status = status(state, self.page);
        let pad = (width * 0.103).clamp(10., 35.).round();
        let text_width = width - pad * 2.;
        let size = (text_width / status.heading.chars().count() as f32).clamp(22., 42.5);
        let top = (height * 0.068).min(40.);
        let before = ((height - width * 0.534) * 0.12).clamp(12., 40.);
        ui.stack().w(width).h_fill().children(|ui| {
            landscape(ui, status.pose, width, height);
            ui.column().fill().gap(0).px(pad).pt(top).children(|ui| {
                let (_, drag) = ui
                    .row()
                    .w_fill()
                    .h(40)
                    .items_center()
                    .children_with_response(wordmark);
                if drag.pressed() {
                    ui.drag_window();
                }
                gap(ui, before + 2.);
                ui.text(status.heading).text_size(size).font_bold().w_fill();
                gap(ui, 3.);
                ui.text(status.detail)
                    .text_size(if width < 235. { 15. } else { 18.5 })
                    .muted()
                    .w_fill();
                if state.settings.server.is_some() || state.connected || state.connecting {
                    gap(ui, 17.5);
                    let unsaved = self
                        .capture
                        .is_some_and(|mode| mode != state.settings.capture)
                        || self.port_dirty(state.settings.proxy_port)
                        || self.page == Page::Advanced
                        || self.page == Page::Import
                        || self
                            .editor
                            .as_ref()
                            .is_some_and(settings::ServerForm::dirty);
                    if state.recovery
                        && !state.connected
                        && !state.connecting
                        && !matches!(self.page, Page::Home | Page::Recovery)
                    {
                        if ui
                            .button("恢复网络")
                            .icon(Icon::Wrench)
                            .disabled(state.busy)
                            .clicked()
                        {
                            send(Action::Repair);
                        }
                    } else {
                        power(ui, state, send, text_width.min(188.), unsaved);
                    }
                }
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn uses_the_apk_poses_for_each_connection_state() {
        let mut s = Snapshot::default();
        assert_eq!(status(&s, Page::Home).pose, Pose::Welcome);
        s.connected = true;
        assert_eq!(status(&s, Page::Home).pose, Pose::Rest);
        s.node_health = Some(NodeHealth::Failed);
        assert_eq!(status(&s, Page::Home).pose, Pose::Alert);
        assert_eq!(status(&s, Page::Trouble).pose, Pose::Inspect);
        assert_ne!(SCENES[0].rgba(), SCENES[3].rgba());
    }
}
