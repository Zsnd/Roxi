package dev.roxi.app

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

@Composable
internal fun Search(query: String, placeholder: String, modifier: Modifier = Modifier, change: (String) -> Unit) {
    val focus = LocalFocusManager.current
    OutlinedTextField(query, change, modifier = modifier.fillMaxWidth(), singleLine = true,
        shape = fieldShape, placeholder = { Text(placeholder, maxLines = 1, overflow = TextOverflow.Ellipsis) },
        leadingIcon = { Glyph(Mark.Search, palette.onSurfaceVariant, 20.dp) },
        trailingIcon = if (query.isEmpty()) null else {
            { Tool(Mark.Cross, "清除搜索", tint = palette.onSurfaceVariant) { change("") } }
        },
        keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search, autoCorrectEnabled = false),
        keyboardActions = KeyboardActions(onSearch = { focus.clearFocus() }))
}

@Composable
internal fun Empty(label: String) {
    Box(Modifier.fillMaxWidth().padding(32.dp), Alignment.Center) {
        Text(label, color = palette.onSurfaceVariant, fontSize = 14.sp)
    }
}

@Composable
internal fun FlowsPage(state: UiState, send: (Cmd) -> Unit) {
    val appNames = remember(state.apps) { state.apps.associate { it.pkg to it.name } }
    LaunchedEffect(state.flows.isNotEmpty()) {
        if (!state.appsLoaded && state.flows.isNotEmpty()) send(Cmd.Apps)
    }
    var query by remember { mutableStateOf("") }
    var exit by remember { mutableIntStateOf(0) }
    var network by remember { mutableIntStateOf(0) }
    var selecting by remember { mutableStateOf(false) }
    var failures by remember { mutableStateOf(false) }
    var expanded by remember { mutableStateOf<String?>(null) }
    val list = rememberLazyListState()
    val exits = listOf("全部", "代理", "直连", "其他")
    val protocols = listOf("协议", "TCP", "UDP")
    val filtered = remember(state.flows, appNames, query, exit, network, failures) {
        val needle = query.trim()
        state.flows.filter {
            (!failures || it.failure.isNotEmpty()) && (exit == 0 || it.exit == exits[exit]) && (network == 0 || it.network == protocols[network]) &&
                (needle.isEmpty() || it.target.contains(needle, true) || it.app.contains(needle, true) ||
                    appNames[it.app]?.contains(needle, true) == true || it.rule.contains(needle, true))
        }
    }
    LaunchedEffect(query, exit, network, failures) { list.scrollToItem(0) }
    Column(Modifier.fillMaxSize().padding(horizontal = 16.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Search(query, "搜索地址、应用或规则", Modifier.weight(1f)) { query = it }
            FilterChip(failures, { failures = !failures }, label = { Text("仅失败") })
        }
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            ChoiceBar(exits, exit, Modifier.weight(1f)) { exit = it }
            Box {
                Row(Modifier.clip(fieldShape).background(palette.surface).clickable { selecting = true }
                    .heightIn(min = 48.dp).padding(horizontal = 12.dp),
                    verticalAlignment = Alignment.CenterVertically) {
                    Text(protocols[network], fontSize = 14.sp,
                        color = if (network == 0) palette.onSurfaceVariant else palette.primary)
                    Spacer(Modifier.width(4.dp))
                    Glyph(Mark.Expand, palette.onSurfaceVariant, 16.dp)
                }
                DropdownMenu(expanded = selecting, onDismissRequest = { selecting = false }) {
                    protocols.forEachIndexed { index, name ->
                        DropdownMenuItem(
                            text = { Text(if (index == 0) "全部协议" else name) },
                            onClick = { network = index; selecting = false },
                            trailingIcon = if (network == index) {
                                { Glyph(Mark.Check, palette.primary, 18.dp) }
                            } else null)
                    }
                }
            }
        }
        if (filtered.isEmpty()) Empty(if (state.flows.isEmpty()) "暂无连接" else "未找到匹配的连接")
        else LazyColumn(Modifier.fillMaxSize(), state = list, contentPadding = PaddingValues(bottom = 16.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp)) {
            items(filtered, key = { it.id }) { flow ->
                FlowRow(flow, appNames[flow.app], expanded == flow.id) { expanded = if (expanded == flow.id) null else flow.id }
            }
        }
    }
}

@Composable
private fun FlowRow(flow: Flow, appName: String?, expanded: Boolean, toggle: () -> Unit) {
    val tint = when (flow.exit) {
        "代理" -> palette.primary
        "直连" -> palette.secondary
        else -> palette.onSurfaceVariant
    }
    Column(Modifier.panel().clickable(onClick = toggle).padding(16.dp, 12.dp),
        verticalArrangement = Arrangement.spacedBy(5.dp)) {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Text(flow.target, Modifier.weight(1f), fontSize = 15.sp, lineHeight = 21.sp,
                maxLines = if (expanded) Int.MAX_VALUE else 1, overflow = TextOverflow.Ellipsis,
                fontWeight = FontWeight.SemiBold)
            Text(flow.exit, fontSize = 14.sp, color = tint, fontWeight = FontWeight.SemiBold)
        }
        Row(verticalAlignment = Alignment.CenterVertically) {
            val label = listOf(flow.network, appName ?: flow.app).filter { it.isNotBlank() }.joinToString(" · ")
            Box(Modifier.size(7.dp).background(if (flow.active) tint else palette.outlineVariant, CircleShape))
            Spacer(Modifier.width(6.dp))
            Text(label, Modifier.weight(1f), fontSize = 13.sp, color = palette.onSurfaceVariant,
                lineHeight = 19.sp, maxLines = if (expanded) Int.MAX_VALUE else 1, overflow = TextOverflow.Ellipsis)
            Spacer(Modifier.width(8.dp))
            Glyph(Mark.Up, palette.onSurfaceVariant, 14.dp)
            Hint(amount(flow.up))
            Spacer(Modifier.width(8.dp))
            Glyph(Mark.Down, palette.onSurfaceVariant, 14.dp)
            Hint(amount(flow.down))
        }
        if (flow.failure.isNotEmpty()) {
            val count = if (flow.attempts == 1) "" else " × ${flow.attempts} · 最近一次"
            val duration = if (flow.durationMs < 0) "" else " · ${flow.durationMs} ms"
            Text(flow.failure + count + duration, color = palette.error, fontSize = 13.sp)
        }
        if (expanded) {
            HorizontalDivider(Modifier.padding(vertical = 3.dp), color = palette.outlineVariant)
            if (appName != null && appName != flow.app) {
                Text(flow.app, color = palette.onSurfaceVariant, fontSize = 13.sp, lineHeight = 20.sp)
            }
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Text(flow.rule, Modifier.weight(1f), fontSize = 13.sp, lineHeight = 20.sp,
                    color = palette.onSurfaceVariant)
                Hint(when {
                    flow.active -> "连接中"
                    flow.durationMs < 0 || flow.failure.isNotEmpty() -> "已结束"
                    else -> "已结束 · ${flow.durationMs} ms"
                })
            }
        }
    }
}
