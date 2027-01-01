package dev.roxi.app

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

@Composable
internal fun Search(query: String, placeholder: String, modifier: Modifier = Modifier, change: (String) -> Unit) {
    val focus = LocalFocusManager.current
    OutlinedTextField(query, change, modifier = modifier.fillMaxWidth(), singleLine = true,
        shape = fieldShape, placeholder = { Text(placeholder, maxLines = 1, overflow = TextOverflow.Ellipsis) },
        colors = OutlinedTextFieldDefaults.colors(focusedContainerColor = palette.surface,
            unfocusedContainerColor = palette.surface, unfocusedBorderColor = palette.outlineVariant),
        leadingIcon = { Glyph(Mark.Search, ink, 24.dp) },
        trailingIcon = if (query.isEmpty()) null else {
            { Tool(Mark.Cross, "清除搜索", tint = palette.onSurfaceVariant) { change("") } }
        },
        keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search, autoCorrectEnabled = false),
        keyboardActions = KeyboardActions(onSearch = { focus.clearFocus() }))
}

@Composable
internal fun Empty(label: String) {
    Box(Modifier.fillMaxWidth().padding(32.dp), Alignment.Center) {
        Text(label, color = palette.onSurfaceVariant, textAlign = TextAlign.Center, fontSize = 14.sp)
    }
}

private val exits = listOf("全部", "代理", "直连", "其他")
private val protocols = listOf("全部", "TCP", "UDP")

@Composable
internal fun FlowsPage(state: UiState, send: (Cmd) -> Unit, flowSearch: MutableState<String>, detail: (Flow) -> Unit) {
    val appNames = remember(state.apps) { state.apps.associate { it.pkg to it.name } }
    LaunchedEffect(state.flows.isNotEmpty()) {
        if (!state.appsLoaded && state.flows.isNotEmpty()) send(Cmd.Apps)
    }
    // A search can contain a domain name. Only anonymous filter indices and scroll position may be saved.
    var query by flowSearch
    var exit by rememberSaveable { mutableIntStateOf(0) }
    var network by rememberSaveable { mutableIntStateOf(0) }
    var failures by rememberSaveable { mutableStateOf(false) }
    var selecting by remember { mutableStateOf(false) }
    val list = rememberLazyListState()
    val filtered = remember(state.flows, appNames, query, exit, network, failures) {
        val needle = query.trim()
        state.flows.filter {
            (!failures || it.failure.isNotEmpty()) && (exit == 0 || it.exit == exits[exit]) &&
                (network == 0 || it.network == protocols[network]) &&
                (needle.isEmpty() || it.target.contains(needle, true) || it.app.contains(needle, true) ||
                    appNames[it.app]?.contains(needle, true) == true || it.rule.contains(needle, true))
        }
    }
    if (selecting) FlowFilter(exit, network, dismiss = { selecting = false }) { nextExit, nextNetwork ->
        exit = nextExit
        network = nextNetwork
        selecting = false
        list.requestScrollToItem(0)
    }
    Column(Modifier.fillMaxSize().padding(horizontal = 16.dp, vertical = 8.dp),
        verticalArrangement = Arrangement.spacedBy(10.dp), horizontalAlignment = Alignment.CenterHorizontally) {
        Search(query, "搜索地址、应用或规则") {
            query = it
            list.requestScrollToItem(0)
        }
        Row(Modifier.fillMaxWidth().selectableGroup(), verticalAlignment = Alignment.CenterVertically) {
            listOf("全部", "仅失败").forEachIndexed { index, title ->
                val selected = failures == (index == 1)
                Box(Modifier.heightIn(min = 48.dp).selectable(selected, role = Role.RadioButton) {
                    failures = index == 1
                    list.requestScrollToItem(0)
                }, Alignment.Center) {
                    Text(title, Modifier.clip(CircleShape)
                        .background(if (selected) palette.primaryContainer else Color.Transparent)
                        .padding(horizontal = 14.dp, vertical = 7.dp),
                        color = if (selected) palette.onPrimaryContainer else palette.onSurfaceVariant,
                        fontWeight = FontWeight.SemiBold)
                }
            }
            Spacer(Modifier.weight(1f))
            TextButton(onClick = { selecting = true }) {
                val active = exit != 0 || network != 0
                val tint = if (active) palette.primary else palette.onSurfaceVariant
                Glyph(Mark.Filter, tint, 20.dp)
                Spacer(Modifier.width(6.dp))
                Text(if (active) "筛选 · ${listOf(exit, network).count { it != 0 }}" else "筛选",
                    color = tint, fontSize = 16.sp)
            }
        }
        if (filtered.isEmpty()) {
            Empty(when {
                state.flows.isNotEmpty() -> "未找到匹配的连接"
                state.status == Status.STOPPED -> "开启 VPN 后，在这里查看最近的连接"
                else -> "暂无连接记录"
            })
        } else {
            LazyColumn(Modifier.weight(1f, fill = false).panel(), state = list) {
                itemsIndexed(filtered, key = { _, flow -> flow.id }) { index, flow ->
                    FlowRow(flow, appNames[flow.app]) { detail(flow) }
                    if (index != filtered.lastIndex) PanelLine()
                }
            }
            Hint("只显示最近的连接")
        }
    }
}

@Composable
private fun FlowFilter(exit: Int, protocol: Int, dismiss: () -> Unit, apply: (Int, Int) -> Unit) {
    var nextExit by remember { mutableIntStateOf(exit) }
    var nextProtocol by remember { mutableIntStateOf(protocol) }
    AlertDialog(onDismissRequest = dismiss, title = { Text("筛选连接") },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                Text("实际出口")
                ChoiceBar(exits, nextExit) { nextExit = it }
                Text("协议")
                ChoiceBar(protocols, nextProtocol) { nextProtocol = it }
            }
        },
        confirmButton = { TextButton(onClick = { apply(nextExit, nextProtocol) }) { Text("应用") } },
        dismissButton = {
            TextButton(onClick = { nextExit = 0; nextProtocol = 0 }) { Text("重置") }
            TextButton(onClick = dismiss) { Text("取消") }
        })
}

@Composable
private fun FlowRow(flow: Flow, appName: String?, open: () -> Unit) {
    val failed = flow.failure.isNotEmpty()
    val tint = when {
        failed -> warningInk
        flow.exit == "代理" -> palette.primary
        flow.exit == "直连" -> goodInk
        else -> palette.onSurfaceVariant
    }
    Row(Modifier.fillMaxWidth().clickable(role = Role.Button, onClick = open)
        .heightIn(min = 74.dp).padding(16.dp, 12.dp),
        verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(4.dp)) {
            Text(flow.target, fontSize = 17.sp, fontWeight = FontWeight.Bold, maxLines = 1,
                overflow = TextOverflow.Ellipsis)
            Text(listOf(flow.network, appName ?: flow.app).filter { it.isNotBlank() }.joinToString(" · "),
                color = palette.onSurfaceVariant, fontSize = 14.sp, lineHeight = 20.sp, maxLines = 1,
                overflow = TextOverflow.Ellipsis)
        }
        if (failed) Glyph(Mark.Alert, tint, 19.dp)
        Text(if (failed) "失败" else flow.exit, fontWeight = FontWeight.SemiBold, color = tint)
        Glyph(Mark.Next, ink, 18.dp)
    }
}

// Traffic.kt stores the destination as host:port. Never interpret a literal IP, wildcard,
// local suffix, pasted URL or malformed endpoint as a new exact domain rule.
internal fun Flow.ruleDomain(): String? {
    val host = target.substringBefore(':')
    if (':' in target) {
        val port = target.substringAfter(':')
        if (port.any { it !in '0'..'9' } || (port.toIntOrNull() ?: 0) !in 1..65535) return null
    }
    if (host.any { it.isWhitespace() || it.isISOControl() }) return null
    val domain = runCatching { previewHost(host) }.getOrNull() ?: return null
    if ('.' !in domain || listOf("localhost", "lan", "local", "home.arpa").any {
            domain == it || domain.endsWith(".$it")
        }) return null
    return domain
}

internal fun Flow.ruleForEditing(rules: List<Rule>): Rule? {
    val domain = ruleDomain() ?: return null
    val matches = rules.filter { !it.isApp && it.value.trim().removeSuffix(".").equals(domain, true) }
    return matches.firstOrNull { it.enabled } ?: matches.firstOrNull() ?: Rule(domain, proxy = true)
}

@Composable
internal fun FlowDetailPage(flow: Flow, state: UiState, edit: (Rule) -> Unit) {
    val latest = state.flows.firstOrNull { it.id == flow.id && it.epoch == flow.epoch }
    val row = latest ?: flow
    val rule = remember(row.target, state.rules) { row.ruleForEditing(state.rules) }
    val appName = state.apps.firstOrNull { it.pkg == row.app }?.name
    val failed = row.failure.isNotEmpty()
    Column(Modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(16.dp),
        verticalArrangement = Arrangement.spacedBy(16.dp)) {
        Column(Modifier.panel().padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Text(row.target, color = ink, fontWeight = FontWeight.ExtraBold, fontSize = 24.sp, lineHeight = 32.sp)
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                if (failed) Glyph(Mark.Alert, warningInk, 21.dp)
                Text(when {
                    row.attempts > 1 -> "${row.failure} × ${row.attempts}"
                    failed -> row.failure
                    row.active && latest == null -> "上次采集时连接中"
                    row.active -> "连接中"
                    else -> "已结束"
                }, color = palette.onSurfaceVariant, fontWeight = FontWeight.Medium)
            }
            Text(buildList {
                if (row.network.isNotBlank()) add(row.network)
                if (!row.active && row.durationMs >= 0) add("耗时 ${row.durationMs} ms")
            }.joinToString(" · "), color = palette.onSurfaceVariant)
        }
        SectionHeading("分流结果")
        Column(Modifier.panel()) {
            FlowFact(Mark.Apps, "应用", if (appName != null && appName != row.app) "$appName\n${row.app}" else row.app)
            PanelLine()
            FlowFact(Mark.Server, "实际出口", row.exit)
            PanelLine()
            FlowFact(Mark.Branch, "命中规则", row.rule)
        }
        if (rule != null) {
            Row(Modifier.fillMaxWidth().clip(fieldShape).background(palette.primaryContainer).padding(14.dp),
                horizontalArrangement = Arrangement.spacedBy(10.dp), verticalAlignment = Alignment.CenterVertically) {
                Glyph(Mark.Info, palette.onPrimaryContainer, 22.dp)
                Text(when {
                    !rule.enabled -> "这条规则已停用，可在自定义规则中重新开启"
                    state.mode != Mode.RULE -> "切回「按规则」后，规则才对新连接生效"
                    else -> "规则仅对该域名的新连接生效"
                },
                    fontSize = 15.sp, lineHeight = 21.sp, color = palette.onPrimaryContainer)
            }
            ActionButton(if (rule in state.rules) "编辑此域名的规则" else "为此域名设置规则",
                { edit(rule) }, enabled = !state.switching)
        }
        Text("上传 ${amount(row.up)}  ·  下载 ${amount(row.down)}", Modifier.fillMaxWidth(),
            textAlign = TextAlign.Center, fontSize = 14.sp, color = palette.onSurfaceVariant)
    }
}

@Composable
private fun FlowFact(mark: Mark, title: String, content: String) {
    Row(Modifier.fillMaxWidth().heightIn(min = 62.dp).padding(16.dp, 12.dp),
        verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
        Glyph(mark, ink, 24.dp)
        Text(title, fontWeight = FontWeight.SemiBold)
        Text(content, Modifier.weight(1f), textAlign = TextAlign.End, color = palette.onSurfaceVariant)
    }
}
