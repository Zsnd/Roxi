package dev.roxi.app

import androidx.compose.foundation.layout.*
import androidx.compose.foundation.selection.toggleable
import androidx.compose.material3.*
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextGeometricTransform
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

@Composable
internal fun Wordmark(large: Boolean = false) {
    val font = if (large) 48.sp else 43.sp
    val accent = palette.primary
    Text("Roxi", Modifier.drawWithContent {
        drawContent()
        drawCircle(accent, size.height * .093f,
            center = Offset(size.width - size.height * .12f, size.height * .235f))
    }, color = ink, fontWeight = FontWeight.Black, letterSpacing = (-1).sp,
        fontSize = font, lineHeight = font * 1.16f,
        style = TextStyle(textGeometricTransform = TextGeometricTransform(scaleX = 1.1f)))
}

internal data class HomeStatus(
    val title: String, val detail: String, val scene: Scene, val issue: Boolean = false,
    val setupMode: Mode? = null
)

// Capture and reachability are independent. Failed handshakes do not release the VPN.
internal fun UiState.homeStatus(consentDenied: Boolean): HomeStatus {
    if (node == null) return HomeStatus("添加第一台服务器", "支持 Hysteria 2 配置", Scene.Welcome,
        setupMode = mode.takeUnless { it == Mode.RULE })
    when (status) {
        Status.STOPPED -> return if (consentDenied)
            HomeStatus("VPN 未开启", "服务器已保存，尚未获得 VPN 授权", Scene.Alert)
        else HomeStatus("未连接", "打开 VPN 即可开始使用", Scene.Welcome)
        Status.STARTING -> return HomeStatus("正在连接", "正在启动 VPN", Scene.Inspect)
        Status.STOPPING -> return HomeStatus("正在断开", "正在停止 VPN", Scene.Inspect)
        Status.RUNNING -> Unit
    }
    if (health == NodeHealth.NO_NETWORK) return HomeStatus("等待网络", "VPN 仍在运行，当前没有可用网络", Scene.Alert, true)
    if (mode == Mode.DIRECT || health == NodeHealth.DIRECT) return HomeStatus("全部直连", "VPN 仍在运行，不经过代理服务器", Scene.Rest)
    if (!probes && !testing) return HomeStatus("VPN 已开启", "主动探测已关闭", Scene.Rest)
    return when (health) {
        NodeHealth.AVAILABLE -> HomeStatus("已连接", "服务器可用", Scene.Rest)
        NodeHealth.CURRENT_ONLY -> HomeStatus("已连接", "当前连接可用，新建连接失败", Scene.Alert, true)
        NodeHealth.UNREACHABLE -> HomeStatus("服务器不可用", "已尝试重连，未能恢复", Scene.Alert, true)
        NodeHealth.CHECK_FAILED -> HomeStatus("检测失败", "VPN 仍在运行，服务器状态未知", Scene.Alert, true)
        NodeHealth.CHECKING -> HomeStatus("正在验证", "VPN 已开启，正在检查服务器", Scene.Inspect)
        else -> HomeStatus("VPN 已开启", "尚未检测服务器", Scene.Rest)
    }
}

@Composable
internal fun HomePage(
    state: UiState, send: (Cmd) -> Unit, consentDenied: Boolean, dismissConsent: () -> Unit, compact: Boolean,
    configure: () -> Unit, routing: () -> Unit, troubleshoot: () -> Unit, check: () -> Unit
) {
    val presentation = state.homeStatus(consentDenied)
    val retry = consentDenied && state.status == Status.STOPPED
    val rowHeight = if (compact) 62.dp else 78.dp
    Column(Modifier.fillMaxWidth().padding(horizontal = 17.dp).padding(bottom = 24.dp)) {
        Column(Modifier.padding(start = 19.dp, end = 6.dp, top = if (compact) 12.dp else 24.dp)) {
            Text(presentation.title, Modifier.semantics { heading() }, color = ink,
                fontWeight = FontWeight.ExtraBold,
                fontSize = if (presentation.title.length > 6) 30.sp else 40.sp, lineHeight = 48.sp)
            Spacer(Modifier.height(5.dp))
            Row(verticalAlignment = Alignment.CenterVertically) {
                if (presentation.issue) {
                    Glyph(Mark.Alert, warningInk, 22.dp)
                    Spacer(Modifier.width(9.dp))
                }
                Text(presentation.detail, fontSize = 19.sp, lineHeight = 26.sp,
                    color = palette.onSurfaceVariant)
            }
        }
        Spacer(Modifier.height(if (compact) 14.dp else 32.dp))
        if (state.node == null) {
            presentation.setupMode?.let { mode ->
                Column(Modifier.panel()) {
                    MenuRow(Mark.Branch, "分流模式", mode.title, !state.switching, rowHeight, routing)
                }
                Spacer(Modifier.height(14.dp))
            }
            ActionButton("扫码导入", { send(Cmd.ScanQr) }, mark = Mark.Scan)
            Spacer(Modifier.height(14.dp))
            ActionButton("粘贴链接", { send(Cmd.ImportLink) }, mark = Mark.Clipboard, secondary = true)
            Spacer(Modifier.height(22.dp))
            Column(Modifier.panel()) {
                MenuRow(Mark.File, "导入 YAML 文件") { send(Cmd.ImportYaml) }
                PanelLine()
                MenuRow(Mark.Edit, "手动填写", onClick = configure)
            }
        } else {
            Column(Modifier.panel()) {
                if (!retry) {
                    val running = state.status == Status.RUNNING || state.status == Status.STOPPING
                    Row(Modifier.fillMaxWidth()
                        .toggleable(running, enabled = !state.switching, role = Role.Switch) { send(Cmd.Toggle) }
                        .heightIn(min = rowHeight).padding(horizontal = 19.dp, vertical = 8.dp),
                        verticalAlignment = Alignment.CenterVertically) {
                        Glyph(Mark.Shield, ink, 30.dp)
                        Text(when (state.status) {
                            Status.STARTING -> "正在开启 VPN"
                            Status.STOPPING -> "正在停止 VPN"
                            Status.RUNNING -> "VPN 已开启"
                            Status.STOPPED -> "VPN 未开启"
                        }, Modifier.weight(1f).padding(horizontal = 14.dp),
                            fontSize = 19.sp, fontWeight = FontWeight.SemiBold)
                        Switch(running, null, enabled = !state.switching)
                    }
                    PanelLine()
                }
                MenuRow(Mark.Server, "服务器", state.node.name.ifBlank { state.node.host },
                    !state.switching, rowHeight, configure)
                PanelLine()
                MenuRow(Mark.Branch, "分流模式", state.mode.title, !state.switching, rowHeight, routing)
            }
            Spacer(Modifier.height(if (compact) 16.dp else 36.dp))
            if (retry) {
                ActionButton("重新授权并启动", { send(Cmd.Toggle) }, mark = Mark.Shield)
                TextButton(dismissConsent, Modifier.align(Alignment.CenterHorizontally)) { Text("稍后再说") }
            } else if (presentation.issue) {
                ActionButton("检查连接", check, mark = Mark.Help)
            } else {
                ActionButton("排查问题", troubleshoot, mark = Mark.Help, secondary = true)
            }
        }
    }
}
