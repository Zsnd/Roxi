use super::home::bytes;
use super::*;
use crate::adaptive::{Advice, Hint, Mode, Stage, View};

impl UiState {
    pub(super) fn adaptive_entry(&mut self, ui: &mut Ui<'_>, state: &Snapshot) {
        if state.settings.policy != Policy::Rule {
            return;
        }
        let label = if !state.settings.adaptive {
            "自适应  关".to_owned()
        } else if state.connected && !state.adaptive_active {
            "自适应  暂停".to_owned()
        } else if state.assessments.is_empty() {
            "自适应  开".to_owned()
        } else {
            format!("自适应  {}", state.assessments.len())
        };
        if ui
            .button(label)
            .small()
            .ghost()
            .icon_end(Icon::ChevronRight)
            .clicked()
        {
            self.navigate(Page::Adaptive);
        }
    }

    pub(super) fn assessments(
        &mut self,
        ui: &mut Ui<'_>,
        state: &Snapshot,
        _send: &mut dyn FnMut(Action),
    ) {
        let status = if !state.settings.adaptive {
            Some("自适应分流已关闭")
        } else if state.settings.policy != Policy::Rule {
            Some("仅在按规则模式下启用")
        } else if !state.connected {
            Some("连接后自动评估")
        } else if state.node_unhealthy || state.pending_rules() {
            Some("等待节点和规则就绪")
        } else if !state.adaptive_active {
            Some("当前网络暂不评估")
        } else if state.assessments.is_empty() {
            Some("等待未命中规则的连接")
        } else {
            None
        };
        if let Some(text) = status {
            ui.text(text).muted();
            return;
        }
        ui.text("仅评估未命中规则的连接。直连时，网站可见你的公网 IP。")
            .text_sm()
            .muted()
            .w_fill();
        for v in &state.assessments {
            ui.key((&v.target.host, &v.target.process), |ui| {
                ui.card().rounded(14).p(CARD_PADDING).gap(8).children(|ui| {
                    ui.row().w_fill().gap(8).items_center().children(|ui| {
                        ui.text(&v.target.host).font_semibold().w_fill().truncate();
                        ui.badge(match v.mode {
                            Mode::Trial => "直连试用",
                            Mode::Direct => "自动直连",
                            Mode::Observe if v.cooling => "代理 · 冷却中",
                            Mode::Observe => "代理 · 评估中",
                        });
                    });
                    let app = v
                        .target
                        .process
                        .rsplit(['/', '\\'])
                        .next()
                        .unwrap_or_default();
                    ui.text(app).text_sm().muted().w_fill().truncate();
                    let c = &v.comparison;
                    if v.tested == 0 && c.proxy_n == 0 && c.direct_n == 0 {
                        ui.text(reason(v)).text_sm().muted().w_fill();
                        return;
                    }
                    ui.separator();
                    let title = match c.stage {
                        Stage::Download => "持续下载",
                        Stage::Body => "前 512 KB",
                        Stage::Small => "前 64 KB",
                        Stage::Page => "前 4 KB",
                    };
                    ui.row().w_fill().gap(6).children(|ui| {
                        let columns = if v.tested == 0 {
                            &["线路", title, "样本"][..]
                        } else {
                            &["线路", "TLS 握手", "成功", title, "样本"][..]
                        };
                        for &text in columns {
                            ui.text(text).w_fill().muted().text_sm();
                        }
                    });
                    for (exit, delay, ok, x, n) in [
                        ("直连", v.direct_ms, v.direct_ok, c.direct, c.direct_n),
                        ("代理", v.proxy_ms, v.proxy_ok, c.proxy, c.proxy_n),
                    ] {
                        ui.row().w_fill().gap(6).children(|ui| {
                            let ms = |d| {
                                if d == 0 {
                                    "—".to_owned()
                                } else {
                                    format!("{d} ms")
                                }
                            };
                            let measured = if c.stage == Stage::Download && x > 0 {
                                format!("{}/s", bytes(x))
                            } else {
                                ms(x)
                            };
                            ui.text(exit).text_sm().w_fill();
                            if v.tested > 0 {
                                for value in [ms(delay), format!("{ok}/{}", v.tested)] {
                                    ui.text(value).text_sm().tabular_nums(true).w_fill();
                                }
                            }
                            for value in [measured, n.to_string()] {
                                ui.text(value).text_sm().tabular_nums(true).w_fill();
                            }
                        });
                    }
                    ui.text(reason(v)).text_sm().muted().w_fill();
                });
            });
        }
    }
}

fn reason(v: &View) -> String {
    if v.mode == Mode::Trial {
        return format!("剩余 {} 次试用", v.remaining);
    }
    if v.mode == Mode::Direct {
        if v.rechecking {
            return "复核线路表现".into();
        }
        return "当前网络 · 长期记忆".into();
    }
    if v.cooling {
        return "新连接沿用原规则".into();
    }
    if v.tested == 0 {
        return "等待传输样本".into();
    }
    if v.advice != Advice::Hold {
        let route = if v.advice == Advice::Direct {
            "直连"
        } else {
            "代理"
        };
        return format!(
            "{route}{}更快",
            if v.comparison.stage == Stage::Download {
                "下载"
            } else {
                "传输"
            }
        );
    }
    if v.direct_ok < v.tested || v.proxy_ok < v.tested {
        return "线路不稳定，沿用代理".into();
    }
    if v.comparison.direct_n == 3 && v.comparison.proxy_n == 3 {
        return "优势不明显，沿用代理".into();
    }
    let label = match v.hint {
        Hint::Direct => "直连握手较快",
        Hint::Proxy => "代理握手较快",
        _ => "握手速度接近",
    };
    format!("{label} · 传输样本不足")
}
