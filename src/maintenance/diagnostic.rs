//! Only literal labels, counts and validated ruleset revisions may cross this boundary.
//! Never include free-form status messages, hostnames, paths or connection history.
use crate::model::{Snapshot, UpdateIssue};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Issue {
    Node,
    Network,
    Core,
    Rules,
    Recovery,
    Permission,
    Profile,
    Other,
}

pub fn classify(message: &str) -> Issue {
    let mentions = |labels: &[&str]| labels.iter().any(|label| message.contains(label));
    if mentions(&["修复网络", "恢复网络", "网络清理", "撤销接管"]) {
        Issue::Recovery
    } else if mentions(&["权限", "管理员", "授权"]) {
        Issue::Permission
    } else if mentions(&["节点", "密码", "证书", "TLS", "握手"]) {
        Issue::Node
    } else if mentions(&["规则", "MRS"]) {
        Issue::Rules
    } else if mentions(&["核心", "Mihomo", "运行文件"]) {
        Issue::Core
    } else if mentions(&["网络", "系统代理", "网卡", "TUN", "DNS", "路由", "端口"]) {
        Issue::Network
    } else if mentions(&["设置", "配置", "文件", "保存", "流量"]) {
        Issue::Profile
    } else {
        Issue::Other
    }
}

impl Issue {
    fn label(self) -> &'static str {
        match self {
            Self::Node => "节点连接",
            Self::Network => "网络接管",
            Self::Core => "代理核心",
            Self::Rules => "规则处理",
            Self::Recovery => "网络恢复",
            Self::Permission => "权限",
            Self::Profile => "配置或存储",
            Self::Other => "其他错误",
        }
    }
}

// Match exactly the labels produced by engine::rules, even on a corrupt local cache.
fn revision(label: &str) -> &str {
    if label == "缺失或损坏" {
        return label;
    }
    let raw = label.strip_prefix("内置 ").unwrap_or(label);
    if let Some((date, hash)) = raw.split_once(" · ")
        && date.len() == 10
        && date.bytes().enumerate().all(|(index, byte)| match index {
            4 | 7 => byte == b'-',
            _ => byte.is_ascii_digit(),
        })
        && hash.len() == 8
        && hash.bytes().all(|b| b.is_ascii_hexdigit())
    {
        label
    } else {
        "未知"
    }
}

pub fn diagnostics(state: &Snapshot) -> String {
    let status = if state.cancelling {
        "取消中"
    } else if state.connecting {
        "连接中"
    } else if state.connected {
        "已连接"
    } else {
        "已停止"
    };
    let repair = match state.last_repair {
        Some(true) => "修复成功",
        Some(false) => "修复失败",
        None => "本次未修复",
    };
    let network = if state.recovery || state.repair_only {
        "待恢复"
    } else if state.node_unhealthy() {
        "节点异常"
    } else if state.node_health == Some(crate::model::NodeHealth::CurrentOnly) {
        "当前连接可用，新建连接失败"
    } else if state.connected {
        "未报告异常"
    } else {
        "未检测"
    };
    let update = match state.update_issue {
        Some(UpdateIssue::Load) => "加载失败",
        Some(UpdateIssue::Download) => "下载失败",
        None if state.updating => "更新中",
        None if state.pending_rules() => "待加载",
        None => "无更新错误",
    };
    let last = state
        .last_error
        .or_else(|| state.error.then(|| classify(&state.message)));
    let active = state.active_rules.as_deref().map_or("未加载", revision);
    let admin = if state.admin {
        "管理员"
    } else {
        "普通用户"
    };
    let traffic = if state.traffic_read_only {
        "只读"
    } else {
        "可写"
    };
    let mut report = format!(
        "Roxi v{} · Windows x64 · {admin}\r\n\
         连接　{status} · {} · {}\r\n\
         网络　{network} · {repair}\r\n\
         本地规则　{}\r\n\
         生效规则　{active}\r\n\
         规则更新　{update}\r\n\
         流量记录　{traffic}\r\n\
         最近错误　{}",
        env!("CARGO_PKG_VERSION"),
        state.settings.capture.label(),
        state.settings.policy.label(),
        revision(&state.rules_version),
        last.map_or("无", Issue::label),
    );
    if let Some(stack) = state.ipv4_only {
        report.push_str(if stack {
            "\r\n直连　只尝试 IPv4"
        } else {
            "\r\n直连　未限制地址族"
        });
    }
    if let Some(result) = &state.connectivity {
        report.push_str("\r\n上次网络检测\r\n");
        report.push_str(&result.summary().replace('\n', "\r\n"));
    }
    if let Some((first, _)) = state.timeline.front() {
        use std::fmt::Write;
        report.push_str("\r\n近期事件（相对时间）");
        for (at, event) in &state.timeline {
            let _ = write!(
                report,
                "\r\n+{} 秒　{event}",
                at.saturating_duration_since(*first).as_secs()
            );
        }
    }
    report
}
