//! Controls shared by the desktop detail pane.
use super::*;
use cpui::{CursorIcon, Key, Painter, Rect, Sizing, accesskit::Role};

pub(super) fn gap(ui: &mut Ui<'_>, height: f32) {
    if height > 0. {
        ui.column().h(height).children(|_| {});
    }
}

pub(super) fn panel<'a, T>(ui: &mut Ui<'a>, children: impl FnOnce(&mut Ui<'a>) -> T) -> T {
    let t = ui.theme();
    ui.column()
        .w_fill()
        .gap(0)
        .bg(t.surface)
        .border(1, t.border_strong)
        .rounded(9)
        .children(children)
}

pub(super) fn divider(ui: &mut Ui<'_>) {
    let color = ui.theme().border;
    ui.row().w_fill().px(12).children(|ui| {
        ui.column().w_fill().h(1).bg(color).children(|_| {});
    });
}

pub(super) fn glyph(ui: &mut Ui<'_>, icon: Icon) {
    ui.icon(icon).size(22);
}

// Removing the last server keeps the user's capture and routing choices.
pub(super) fn startup_summary(ui: &mut Ui<'_>, settings: &Settings) {
    let icon = match settings.capture {
        Capture::System => Icon::Monitor,
        Capture::Tun => Icon::Shield,
    };
    let mut text = format!("{} · {}", settings.capture.label(), settings.policy.label());
    let direct = settings.policy == Policy::Direct;
    if direct {
        text.push_str(" · 不经过代理服务器");
    }
    ui.row().w_fill().gap(8).items_center().children(|ui| {
        glyph(ui, icon);
        ui.text(text)
            .text_size(15)
            .w_fill()
            .when(direct, |t| t.font_semibold())
            .when(!direct, |t| t.muted());
    });
}

pub(super) fn note(ui: &mut Ui<'_>, text: &str) {
    let color = ui.theme().muted_foreground;
    ui.row().w_fill().items_center().gap(9).children(|ui| {
        ui.icon(Icon::Info).size(17).text_color(color);
        ui.text(text).text_size(14).muted().w_fill();
    });
}

pub(super) fn primary(ui: &mut Ui<'_>, label: &str, icon: Option<Icon>, disabled: bool) -> bool {
    let button = ui
        .button(label)
        .primary()
        .large()
        .w_fill()
        .disabled(disabled);
    match icon {
        Some(i) => button.icon(i).clicked(),
        None => button.clicked(),
    }
}

// A custom painted control still needs a single tab stop, accessible name,
// activation by keyboard and a focus ring. CPUI supplies the focus ring.
pub(super) fn action(
    ui: &mut Ui<'_>,
    width: impl Into<Sizing>,
    height: f32,
    label: &str,
    paint: impl FnOnce(&mut Painter<'_>),
) -> bool {
    let response = ui
        .canvas(width, height)
        .focusable()
        .keys(&[Key::Enter, Key::Space])
        .aria_role(Role::Button)
        .aria_label(label)
        .rounded(8)
        .paint(paint);
    if response.hovered() {
        ui.set_cursor(CursorIcon::Pointer);
    }
    response.clicked()
        || ui.key_pressed_on(&response, Key::Enter)
        || ui.key_pressed_on(&response, Key::Space)
}

pub(super) fn back_button(ui: &mut Ui<'_>, label: &str) -> bool {
    action(ui, 30, 34., label, |p| {
        let t = *p.theme();
        if p.response().hovered() {
            p.rounded(Rect::new(0., 0., 30., 34.), 8., t.muted);
        }
        p.icon(Icon::ArrowLeft, Rect::new(0., 4., 26., 26.), t.foreground);
    })
}

pub(super) fn entry(ui: &mut Ui<'_>, icon: Icon, title: &str, value: &str) -> bool {
    let t = ui.theme();
    let (button, response) = ui
        .row()
        .h(48)
        .w_fill()
        .items_center()
        .px(14)
        .gap(12)
        .rounded(8)
        .hover(|s| s.bg(t.muted))
        .active(|s| s.bg(t.secondary))
        .children_with_response(|ui| {
            glyph(ui, icon);
            ui.text(title).font_semibold().text_size(17);
            ui.spacer();
            if !value.is_empty() {
                ui.text(value).muted().text_size(15);
            }
            ui.with_theme(
                Theme {
                    spacing: 0.,
                    control_height: 24.,
                    ..t
                },
                |ui| {
                    ui.button("")
                        .w(24)
                        .aria_label(title)
                        .icon(Icon::ChevronRight)
                        .ghost()
                        .clicked()
                },
            )
        });
    if response.hovered() {
        ui.set_cursor(CursorIcon::Pointer);
    }
    response.clicked() || button
}
