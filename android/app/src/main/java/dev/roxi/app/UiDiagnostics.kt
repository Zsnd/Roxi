package dev.roxi.app

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

// Manual checks can run against an isolated tester even when the VPN is stopped.
internal data class ConnectionFinding(val title: String, val note: String, val passed: Boolean = false, val offerServer: Boolean = false)

internal fun UiState.connectionFinding(requested: Boolean = false): ConnectionFinding {
    val test = diagnosis
    val session = when {
        status == Status.STOPPED -> "VPN 未开启"
        mode == Mode.DIRECT -> "VPN 正在全部直连"
        else -> "VPN 仍在运行"
    }
    return when {
        node == null -> ConnectionFinding("尚未添加服务器", "请先添加服务器，再检查连接", offerServer = true)
        switching -> ConnectionFinding(if (status == Status.STARTING) "VPN 正在开启" else "VPN 正在停止",
            if (requested) "VPN 状态稳定后将自动检查连接" else "请等 VPN 启停完成后再检查")
        requested && testing -> ConnectionFinding("等待检查", "当前探测结束后将自动检查连接")
        requested -> ConnectionFinding("正在准备检查", "即将检查当前网络、服务器和代理出口")
        testing -> ConnectionFinding("正在检查连接", "检查当前网络、服务器和代理出口")
        test.network == "无可用网络" -> ConnectionFinding("当前网络不可用", "请连接无线网络或开启移动数据")
        test.session == "失败" -> ConnectionFinding("服务器不可用", "$session，当前连接和新建握手均失败", offerServer = true)
        test.session == "检测失败" -> ConnectionFinding("服务器检测失败", "暂时无法读取检测结果，请重试")
        test.dns == "失败" -> ConnectionFinding("代理 DNS 异常", "服务器可用，域名解析失败")
        test.primary == "失败" && test.backup == "失败" ->
            ConnectionFinding("出口请求失败", "服务器可用，两个测试站请求均失败", offerServer = true)
        test.handshake == "失败" -> ConnectionFinding("新建连接失败", "当前连接仍可用，请稍后重新检查")
        test.primary == "失败" && test.backup.endsWith(" ms") ->
            ConnectionFinding("备用站可用", "主站请求失败，备用站请求成功", passed = true)
        test.primary == "失败" -> ConnectionFinding("主站请求失败", "请重新检查以验证备用站")
        test.primary.endsWith(" ms") && status == Status.RUNNING && mode != Mode.DIRECT && test.dns != "通过" ->
            ConnectionFinding("部分检查通过", "服务器可用，请重新检查代理 DNS")
        test.primary.endsWith(" ms") -> ConnectionFinding("检查通过", when {
            status == Status.STOPPED -> "服务器和测试站可用，VPN 未开启"
            mode == Mode.DIRECT -> "服务器和测试站可用，当前流量全部直连"
            test.session == "已自动重连" -> "服务器已自动重连，测试站可用"
            else -> "服务器和测试站可用"
        }, passed = true)
        else -> ConnectionFinding("尚未完成检查", "请重新检查网络和服务器")
    }
}

private fun Diagnosis.exitSummary() = when {
    primary.endsWith(" ms") -> "正常"
    backup.endsWith(" ms") -> "备用站可用"
    primary == "失败" && backup != "失败" -> "主站失败"
    else -> primary
}

@Composable
internal fun CheckPage(state: UiState, send: (Cmd) -> Unit, requested: Boolean,
    servers: () -> Unit, details: () -> Unit) {
    val test = state.diagnosis
    val finding = state.connectionFinding(requested)
    val busy = state.testing || state.switching || (requested && state.node != null)
    val tint = if (busy) palette.primary else if (finding.passed) goodInk else warningInk
    Column(Modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(16.dp),
        horizontalAlignment = Alignment.CenterHorizontally) {
        Box(Modifier.size(76.dp).background(tint.copy(alpha = 0.13f), CircleShape), Alignment.Center) {
            if (busy) CircularProgressIndicator(Modifier.size(38.dp), color = tint)
            else Glyph(if (finding.passed) Mark.Check else Mark.Alert, tint, 40.dp)
        }
        Spacer(Modifier.height(14.dp))
        Text(finding.title, fontSize = 30.sp, lineHeight = 38.sp, color = ink,
            fontWeight = FontWeight.ExtraBold, textAlign = TextAlign.Center)
        Spacer(Modifier.height(6.dp))
        Text(finding.note, color = palette.onSurfaceVariant, fontSize = 16.sp, lineHeight = 23.sp,
            textAlign = TextAlign.Center)
        Spacer(Modifier.height(20.dp))
        Column(Modifier.panel()) {
            TestRow("当前网络", test.network)
            PanelLine()
            TestRow(state.node?.name?.takeIf { it.isNotBlank() } ?: "服务器", test.session)
            PanelLine()
            TestRow("代理 DNS", test.dns)
            PanelLine()
            TestRow("代理出口", test.exitSummary())
        }
        TextButton(onClick = details, modifier = Modifier.padding(vertical = 8.dp)) {
            Text("查看详细诊断", fontSize = 16.sp, fontWeight = FontWeight.SemiBold)
            Glyph(Mark.Next, palette.primary, 18.dp)
        }
        if (finding.offerServer) {
            val label = when {
                state.node == null -> "添加服务器"
                state.backups.isEmpty() -> "管理服务器"
                else -> "切换服务器"
            }
            ActionButton(label, servers, enabled = !busy)
            if (state.node != null) TextButton(onClick = { send(Cmd.Test) }, enabled = !busy) {
                Text("重新检查", fontWeight = FontWeight.Bold, fontSize = 18.sp)
            }
        } else {
            RetryButton(state, send, requested)
        }
    }
}

@Composable
private fun RetryButton(state: UiState, send: (Cmd) -> Unit, requested: Boolean) {
    val title = when {
        state.node == null -> "尚未添加服务器"
        requested -> "等待检查…"
        state.testing -> "正在检查…"
        else -> "重新检查"
    }
    ActionButton(title, { send(Cmd.Test) },
        enabled = !requested && !state.testing && !state.switching && state.node != null)
}

@Composable
internal fun DiagnosisPage(state: UiState, send: (Cmd) -> Unit, requested: Boolean) {
    val test = state.diagnosis
    Column(Modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(16.dp),
        verticalArrangement = Arrangement.spacedBy(14.dp)) {
        SectionHeading("网络与服务器")
        Column(Modifier.panel()) {
            TestRow("当前网络", test.network, Mark.Globe)
            PanelLine()
            TestRow("节点延迟", test.ping, Mark.Pulse)
            PanelLine()
            TestRow("当前连接", test.session, Mark.Link)
            PanelLine()
            TestRow("新建握手", test.handshake, Mark.Branch)
        }
        SectionHeading("代理出口")
        Column(Modifier.panel()) {
            TestRow("代理 DNS", test.dns, Mark.Server)
            PanelLine()
            TestRow("主站请求", test.primary, Mark.Globe)
            PanelLine()
            TestRow("备用站请求", test.backup, Mark.Globe)
        }
        Row(Modifier.fillMaxWidth().padding(vertical = 4.dp),
            horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
            Glyph(Mark.Info, palette.onSurfaceVariant, 20.dp)
            Text(when {
                requested || state.switching -> state.connectionFinding(requested).note
                test.network == "无可用网络" -> "没有可用网络，无法检查服务器和代理出口"
                test.primary == "跳过" -> "服务器连接未通过，已跳过出口检测"
                state.status == Status.STOPPED -> "VPN 未开启。单独检查服务器时不检查代理 DNS。"
                state.mode == Mode.DIRECT -> "全部直连时不检查代理 DNS。"
                else -> "主站为 Google，手动检查时若主站请求失败，再尝试 Cloudflare。"
            }, color = palette.onSurfaceVariant, fontSize = 14.sp, lineHeight = 20.sp)
        }
        RetryButton(state, send, requested)
    }
}

@Composable
private fun TestRow(title: String, value: String, mark: Mark? = null) {
    val summary = mark == null
    val bad = value == "无可用网络" || value.endsWith("失败")
    val passed = value in listOf("通过", "正常", "可用", "已自动重连", "备用站可用", "直连仅 IPv4")
    val skipped = value == "跳过" || value == "未检测" || value == "—" || value == "不可测"
    val label = when {
        value == "跳过" -> "已跳过"
        value == "—" -> "未检测"
        summary && value in listOf("可用", "通过") -> "正常"
        else -> value
    }
    Row(Modifier.fillMaxWidth().heightIn(min = if (summary) 60.dp else 52.dp).padding(16.dp, 10.dp),
        verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        if (mark != null) Glyph(mark, ink, 22.dp)
        Text(title, Modifier.weight(1f), fontWeight = FontWeight.SemiBold, fontSize = 16.sp,
            maxLines = 2, overflow = TextOverflow.Ellipsis)
        when {
            bad -> Glyph(Mark.Alert, warningInk, 20.dp)
            skipped && summary -> Glyph(Mark.Minus, palette.outline, 20.dp)
            passed -> Glyph(Mark.Check, goodInk, 20.dp)
            value == "检测中" -> CircularProgressIndicator(Modifier.size(16.dp), strokeWidth = 2.dp)
        }
        Text(label, color = if (skipped) palette.onSurfaceVariant else palette.onSurface,
            fontSize = 15.sp, fontWeight = FontWeight.Medium)
    }
}
