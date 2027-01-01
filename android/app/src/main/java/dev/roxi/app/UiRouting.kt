package dev.roxi.app

import android.os.SystemClock
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

@Composable
internal fun RouteRadio(checked: Boolean, enabled: Boolean) {
    val tint = when {
        !enabled -> palette.outline
        checked -> palette.primary
        else -> ink
    }
    Box(Modifier.size(25.dp).border(2.dp, tint, CircleShape), contentAlignment = Alignment.Center) {
        if (checked) Box(Modifier.size(15.dp).background(tint, CircleShape))
    }
}

@Composable
internal fun RoutingNote(text: String, mark: Mark = Mark.Info) {
    Row(Modifier.padding(horizontal = 6.dp, vertical = 4.dp),
        horizontalArrangement = Arrangement.spacedBy(10.dp)) {
        Glyph(mark, palette.onSurfaceVariant, 21.dp)
        Text(text, fontSize = 15.sp, lineHeight = 22.sp, color = palette.onSurfaceVariant)
    }
}

@Composable
internal fun RoutingPage(
    state: UiState, send: (Cmd) -> Unit, rules: () -> Unit, library: () -> Unit, preview: () -> Unit
) {
    var pending by remember { mutableStateOf<Mode?>(null) }
    pending?.let { next ->
        AlertDialog(onDismissRequest = { pending = null },
            title = { Text("切换到「${next.title}」？") },
            text = {
                Text("切换模式可能会短暂中断连接。" + when (next) {
                    Mode.DIRECT -> "VPN 会保持开启，网站可能看到你的公网 IP。"
                    Mode.GLOBAL -> "本机和内网以外的连接将使用代理。"
                    Mode.RULE -> "将恢复自定义规则和规则库分流。"
                })
            },
            confirmButton = {
                TextButton(onClick = { pending = null; send(Cmd.ChangeMode(next)) },
                    enabled = !state.switching) { Text("切换") }
            },
            dismissButton = { TextButton(onClick = { pending = null }) { Text("取消") } })
    }
    Column(Modifier.fillMaxWidth().padding(bottom = 22.dp)) {
        Column(Modifier.padding(start = 16.dp, end = 16.dp, top = 12.dp).panel().selectableGroup()) {
            for (mode in Mode.entries) {
                if (mode != Mode.RULE) PanelLine()
                val active = mode == state.mode
                Row(Modifier.fillMaxWidth().selectable(active, !state.switching, Role.RadioButton) {
                    if (!active) {
                        if (state.status == Status.RUNNING) pending = mode
                        else send(Cmd.ChangeMode(mode))
                    }
                }.heightIn(min = 80.dp).padding(horizontal = 21.dp, vertical = 12.dp),
                    horizontalArrangement = Arrangement.spacedBy(12.dp),
                    verticalAlignment = Alignment.CenterVertically) {
                    Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(3.dp)) {
                        Text(mode.title, fontWeight = FontWeight.Bold, fontSize = 21.sp, lineHeight = 27.sp)
                        Text(when (mode) {
                            Mode.RULE -> "按网站、应用和 IP 选择出口"
                            Mode.GLOBAL -> "本机和内网以外的连接走代理"
                            Mode.DIRECT -> "保留 VPN，不经过代理服务器"
                        }, fontSize = 15.sp, lineHeight = 21.sp, color = palette.onSurfaceVariant)
                    }
                    RouteRadio(active, !state.switching)
                }
            }
        }
        Column(Modifier.padding(start = 16.dp, end = 16.dp, top = 20.dp).panel()) {
            MenuRow(Mark.Sliders, "自定义规则", "${state.rules.size} 条", onClick = rules)
            PanelLine()
            MenuRow(Mark.Layers, "规则库", if (state.updating) "更新中" else "自动更新", onClick = library)
            PanelLine()
            MenuRow(Mark.Search, "域名预演", onClick = preview)
        }
        if (state.mode != Mode.RULE) {
            Box(Modifier.padding(horizontal = 16.dp, vertical = 10.dp)) {
                RoutingNote("当前模式不使用自定义规则、规则库或自适应分流")
            }
        }
    }
}

@Composable
internal fun LibraryPage(state: UiState, send: (Cmd) -> Unit, adaptive: () -> Unit) {
    val lastCheck = state.events.firstOrNull { it.event == Event.RULE_OK || it.event == Event.RULE_FAILED }
    val checked = lastCheck?.takeIf { it.event == Event.RULE_OK }
    val failed = lastCheck?.event == Event.RULE_FAILED || state.ruleStatus.startsWith("更新失败")
    val version = ruleVersion(state.version)
    val adaptiveStatus = when {
        state.mode != Mode.RULE || !state.probes -> "已暂停"
        state.status != Status.RUNNING -> "待连接"
        state.health == NodeHealth.NO_NETWORK -> "等待网络"
        else -> "运行中"
    }
    LazyColumn(Modifier.fillMaxSize(), contentPadding = PaddingValues(horizontal = 16.dp, vertical = 12.dp)) {
        item {
            Column(Modifier.fillMaxWidth().background(palette.primaryContainer, panelShape)
                .padding(horizontal = 16.dp, vertical = 20.dp)) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Glyph(Mark.Layers, ink, 47.dp)
                    VerticalDivider(Modifier.padding(horizontal = 14.dp).height(54.dp), color = palette.outline)
                    Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(5.dp)) {
                        Text(when {
                            state.updating -> "正在检查更新"
                            failed -> "规则更新失败"
                            checked != null -> "内置规则已是最新"
                            else -> "内置规则库"
                        }, fontWeight = FontWeight.Bold, fontSize = 21.sp, lineHeight = 28.sp, color = ink)
                        Text(when {
                            state.updating -> "当前版本 $version"
                            failed -> "已保留原规则 · $version"
                            checked != null -> "${checked.age(SystemClock.elapsedRealtime())}已检查"
                            else -> state.ruleStatus.ifBlank { "当前版本 $version" }
                        }, fontSize = 16.sp, lineHeight = 22.sp, color = palette.onSurfaceVariant)
                    }
                }
                OutlinedButton(onClick = { send(Cmd.Update) }, enabled = !state.updating && !state.switching,
                    modifier = Modifier.padding(top = 14.dp).align(Alignment.CenterHorizontally)
                        .heightIn(min = 48.dp).widthIn(min = 144.dp),
                    shape = RoundedCornerShape(16.dp),
                    border = androidx.compose.foundation.BorderStroke(1.5.dp, palette.primary)) {
                    Text(if (state.updating) "检查中…" else "检查更新", fontWeight = FontWeight.Bold, fontSize = 18.sp)
                }
            }
        }
        item {
            SectionHeading("自动分流", Modifier.padding(start = 6.dp, top = 24.dp, bottom = 16.dp))
            Column(Modifier.panel().clickable(onClickLabel = "查看自适应分流记录", onClick = adaptive).padding(17.dp),
                verticalArrangement = Arrangement.spacedBy(12.dp)) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Glyph(Mark.Branch, ink, 34.dp)
                    VerticalDivider(Modifier.padding(horizontal = 12.dp).height(32.dp), color = palette.outlineVariant)
                    Text("自适应分流", Modifier.weight(1f), fontSize = 19.sp, lineHeight = 25.sp,
                        fontWeight = FontWeight.Bold)
                    Text(adaptiveStatus, color = palette.primary, fontSize = 16.sp, fontWeight = FontWeight.SemiBold)
                }
                Text(when {
                    state.mode != Mode.RULE -> "切回「按规则」后可使用自适应分流"
                    !state.probes -> "主动探测已关闭，可在设置中开启"
                    else -> "未命中规则时，比较直连和代理的表现"
                }, color = palette.onSurfaceVariant, fontSize = 15.sp, lineHeight = 22.sp)
            }
            Box(Modifier.padding(vertical = 14.dp)) {
                RoutingNote("直连时，网站可看到你的公网 IP", Mark.Shield)
            }
        }
        item {
            Column(Modifier.panel()) {
                RoutingDetail("规则来源", "meta-rules-dat")
                PanelLine()
                RoutingDetail("当前版本", version)
                PanelLine()
                RoutingDetail(if (state.mode == Mode.RULE && state.status == Status.RUNNING) "已加载" else "规则库",
                    "${Policy.sources.size} 份规则")
            }
        }
    }
}

@Composable
private fun RoutingDetail(label: String, value: String) {
    Row(Modifier.fillMaxWidth().heightIn(min = 55.dp).padding(horizontal = 16.dp, vertical = 10.dp),
        horizontalArrangement = Arrangement.spacedBy(12.dp), verticalAlignment = Alignment.CenterVertically) {
        Text(label, fontSize = 17.sp, fontWeight = FontWeight.SemiBold)
        Box(Modifier.weight(1f), contentAlignment = Alignment.CenterEnd) {
            Text(value, fontSize = 17.sp, color = palette.onSurfaceVariant)
        }
    }
}

@Composable
internal fun PreviewPage(state: UiState, send: (Cmd) -> Unit) {
    var input by remember { mutableStateOf("") }
    val focus = LocalFocusManager.current
    val ready = state.status == Status.RUNNING && state.mode == Mode.RULE
    val result = state.preview?.takeIf { ready && it.input == input }
    fun preview() {
        if (!ready || input.isBlank()) return
        focus.clearFocus()
        send(Cmd.PreviewDomain(input))
    }
    LazyColumn(Modifier.fillMaxSize(), contentPadding = PaddingValues(horizontal = 16.dp, vertical = 12.dp),
        verticalArrangement = Arrangement.spacedBy(22.dp)) {
        item {
            BasicTextField(input, { input = it.take(300) }, modifier = Modifier.panel()
                .semantics { contentDescription = "域名" },
                textStyle = LocalTextStyle.current.copy(color = palette.onSurface, fontSize = 22.sp,
                    lineHeight = 28.sp, fontWeight = FontWeight.Medium),
                singleLine = true, cursorBrush = SolidColor(palette.primary),
                keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Uri, autoCorrectEnabled = false,
                    imeAction = ImeAction.Go),
                keyboardActions = KeyboardActions(onGo = { preview() })) { field ->
                Column(Modifier.padding(start = 17.dp, top = 14.dp, end = 6.dp, bottom = 8.dp)) {
                    Text("域名", color = palette.onSurfaceVariant, fontSize = 16.sp)
                    Row(Modifier.fillMaxWidth().heightIn(min = 48.dp), verticalAlignment = Alignment.CenterVertically) {
                        Box(Modifier.weight(1f)) {
                            if (input.isEmpty()) Text("example.com", fontSize = 21.sp, color = palette.outline)
                            field()
                        }
                        if (input.isNotEmpty()) Tool(Mark.Cross, "清空域名", tint = palette.onSurfaceVariant) {
                            input = ""
                        }
                    }
                }
            }
        }
        item {
            ActionButton("预演分流", ::preview, enabled = ready && input.isNotBlank())
            if (!ready) Box(Modifier.padding(top = 12.dp)) { RoutingNote("请先开启按规则模式的 VPN") }
        }
        if (result != null) item {
            val (source, method) = remember(result) { result.matchSummary() }
            Column(Modifier.panel()) {
                Column(Modifier.padding(horizontal = 17.dp, vertical = 16.dp),
                    verticalArrangement = Arrangement.spacedBy(12.dp)) {
                    Text("预计出口", fontSize = 16.sp, color = palette.onSurfaceVariant)
                    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                        Glyph(if (result.proxy) Mark.Proxy else Mark.Forward, palette.primary, 36.dp)
                        Text(if (result.proxy) "代理" else "直连", fontWeight = FontWeight.Bold, color = ink,
                            fontSize = 28.sp, lineHeight = 36.sp)
                    }
                }
                PanelLine()
                RoutingDetail("命中规则", source)
                PanelLine()
                RoutingDetail("匹配方式", method)
            }
        }
        item {
            Box(Modifier.fillMaxWidth().background(palette.surfaceVariant, fieldShape).padding(12.dp)) {
                RoutingNote("仅匹配域名，不访问网站或查询 DNS\n实际出口还取决于应用、IP 规则及自适应分流")
            }
        }
        if (result != null) {
            item {
                SectionHeading("匹配顺序")
                val summary = if (result.adaptive) "符合自适应分流条件" else "第一条生效"
                Text("当前版本 ${ruleVersion(state.version)} · $summary",
                    Modifier.padding(top = 6.dp), color = palette.onSurfaceVariant, fontSize = 15.sp)
            }
            itemsIndexed(result.candidates) { i, label ->
                Text("${i + 1}  $label", Modifier.panel().padding(16.dp),
                    color = if (i == 0) palette.primary else palette.onSurfaceVariant)
            }
        }
    }
}

// parsePreview keeps the complete ordered matches as display labels. The first
// match may also be a built-in LAN suffix, which always precedes manual rules.
private fun Preview.matchSummary(): Pair<String, String> {
    val label = candidates.firstOrNull()?.substringBeforeLast(" · ") ?: return "未知" to "未知"
    if (label == "默认出口") return label to "未匹配域名规则"
    if (Policy.sources.any { it.title == label }) return "规则库" to label
    val method = label.substringBefore(" · ")
    val suffix = label.substringAfter(" · ")
    val local = method == "域名后缀" &&
        "DOMAIN-SUFFIX,$suffix,DIRECT" in Policy.lines(Mode.DIRECT, emptyList())
    return (if (local) "本机与内网保护" else "自定义规则") to method
}
