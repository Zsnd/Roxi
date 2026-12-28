package dev.roxi.app

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.retain.retain
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

@Composable
internal fun RulesPage(state: UiState, send: (Cmd) -> Unit, edit: (Rule?) -> Unit, preview: () -> Unit, adaptive: () -> Unit) {
    val apps = remember(state.apps) { state.apps.associate { it.pkg to it.name } }
    LaunchedEffect(state.rules) {
        if (!state.appsLoaded && state.rules.any { it.isApp }) send(Cmd.Apps)
    }
    LazyColumn(Modifier.fillMaxSize(), contentPadding = PaddingValues(16.dp, 10.dp),
        verticalArrangement = Arrangement.spacedBy(10.dp)) {
        item {
            Column(Modifier.panel()) {
                Row(Modifier.fillMaxWidth().padding(start = 14.dp, end = 6.dp, top = 10.dp, bottom = 10.dp),
                    horizontalArrangement = Arrangement.spacedBy(12.dp),
                    verticalAlignment = Alignment.CenterVertically) {
                    TileIcon(Mark.Update)
                    Column(Modifier.weight(1f)) {
                        Text("分流数据", fontWeight = FontWeight.SemiBold)
                        Hint(state.version)
                        Hint(state.ruleStatus)
                    }
                    if (state.updating) {
                        Box(Modifier.size(48.dp), contentAlignment = Alignment.Center) {
                            CircularProgressIndicator(Modifier.size(20.dp), strokeWidth = 2.dp)
                        }
                    } else TextButton(onClick = { send(Cmd.Update) }, enabled = !state.switching) {
                        Text("更新规则")
                    }
                }
                HorizontalDivider(Modifier.padding(horizontal = 16.dp), color = palette.outlineVariant)
                Row(Modifier.fillMaxWidth().clickable(onClick = preview).padding(14.dp),
                    horizontalArrangement = Arrangement.spacedBy(12.dp),
                    verticalAlignment = Alignment.CenterVertically) {
                    TileIcon(Mark.Search)
                    Text("域名预演", Modifier.weight(1f), fontWeight = FontWeight.SemiBold)
                    Hint("离线匹配")
                    Glyph(Mark.Next, palette.onSurfaceVariant, 18.dp)
                }
                HorizontalDivider(Modifier.padding(horizontal = 16.dp), color = palette.outlineVariant)
                Row(Modifier.fillMaxWidth().clickable(onClick = adaptive).padding(14.dp),
                    horizontalArrangement = Arrangement.spacedBy(12.dp),
                    verticalAlignment = Alignment.CenterVertically) {
                    TileIcon(Mark.Branch)
                    Text("自适应分流", Modifier.weight(1f), fontWeight = FontWeight.SemiBold)
                    Hint(when {
                        state.mode != Mode.RULE || !state.probes -> "已暂停"
                        state.adaptive.isNotEmpty() -> state.adaptive.size.toString()
                        else -> "自动"
                    })
                    Glyph(Mark.Next, palette.onSurfaceVariant, 18.dp)
                }
            }
        }
        item {
            Row(Modifier.fillMaxWidth().padding(start = 4.dp, top = 12.dp, end = 4.dp),
                verticalAlignment = Alignment.CenterVertically) {
                Text("手动规则", Modifier.weight(1f), fontSize = 16.sp, fontWeight = FontWeight.SemiBold)
                if (state.rules.isNotEmpty()) Hint(state.rules.size.toString())
            }
        }
        if (state.rules.isEmpty()) item {
            Row(Modifier.panel().clickable(enabled = !state.switching) { edit(null) }.padding(20.dp),
                horizontalArrangement = Arrangement.Center, verticalAlignment = Alignment.CenterVertically) {
                Glyph(Mark.Add, palette.primary)
                Spacer(Modifier.width(8.dp))
                Text("添加规则", color = palette.primary)
            }
        }
        items(state.rules) { rule ->
            Row(Modifier.panel().clickable(enabled = !state.switching) { edit(rule) }
                .padding(horizontal = 16.dp, vertical = 10.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                Column(Modifier.weight(1f)) {
                    val name = if (rule.isApp) apps[rule.value] else null
                    Text(name ?: rule.value, maxLines = 2, overflow = TextOverflow.Ellipsis,
                        color = if (rule.enabled) palette.onSurface else palette.onSurfaceVariant,
                        fontWeight = FontWeight.Medium)
                    val exit = if (rule.proxy) "代理" else "直连"
                    val kind = when {
                        name != null -> rule.value
                        rule.isApp -> "应用"
                        else -> ""
                    }
                    Hint(if (kind.isEmpty()) exit else "$exit · $kind")
                }
                Switch(checked = rule.enabled, enabled = !state.switching, onCheckedChange = {
                    send(Cmd.EnableRule(rule, it))
                })
            }
        }
    }
}

@Composable
internal fun RuleEditor(
    state: UiState, send: (Cmd) -> Unit, original: Rule?, picking: Boolean,
    pick: (Boolean) -> Unit, back: () -> Unit
) {
    var app by retain { mutableStateOf(original?.isApp == true) }
    var domain by retain { mutableStateOf(original?.takeUnless { it.isApp }?.value.orEmpty()) }
    var pkg by retain { mutableStateOf(original?.takeIf { it.isApp }?.value.orEmpty()) }
    var proxy by retain { mutableStateOf(original?.proxy ?: false) }
    var query by retain { mutableStateOf("") }
    var deleting by remember { mutableStateOf(false) }
    var submitted by remember { mutableStateOf<Cmd.EditRule?>(null) }
    val value = if (app) pkg else domain.trim()
    val enabled = !state.switching && submitted == null && (original == null || original in state.rules)

    fun commit(change: Rule?) {
        if (original == change) back()
        else {
            val edit = Cmd.EditRule(original, change)
            submitted = edit
            send(edit)
        }
    }

    LaunchedEffect(state.ruleResult) {
        val result = state.ruleResult ?: return@LaunchedEffect
        if (submitted === result.edit) {
            submitted = null
            if (result.saved) back()
        }
    }
    LaunchedEffect(app) {
        if (app && !state.appsLoaded) send(Cmd.Apps)
    }
    if (deleting) AlertDialog(
        onDismissRequest = { deleting = false }, title = { Text("删除这条规则？") },
        confirmButton = {
            TextButton(onClick = { deleting = false; commit(null) }, enabled = enabled) {
                Text("删除", color = palette.error)
            }
        },
        dismissButton = { TextButton(onClick = { deleting = false }) { Text("取消") } }
    )

    Column(Modifier.fillMaxSize().padding(16.dp), verticalArrangement = Arrangement.spacedBy(14.dp)) {
        if (picking) {
            Search(query, "搜索应用或包名") { query = it }
            val matches = remember(state.apps, query) {
                val needle = query.trim()
                state.apps.filter { it.pkg.contains(needle, true) || it.name.contains(needle, true) }
            }
            when {
                !state.appsLoaded -> Box(Modifier.fillMaxWidth().padding(32.dp), Alignment.Center) {
                    CircularProgressIndicator()
                }
                matches.isEmpty() -> Empty("未找到应用")
                else -> LazyColumn(Modifier.fillMaxWidth().weight(1f)) {
                    items(matches) { item ->
                        Row(Modifier.fillMaxWidth().clickable {
                            pkg = item.pkg
                            pick(false)
                            query = ""
                        }.padding(horizontal = 8.dp, vertical = 13.dp),
                            verticalAlignment = Alignment.CenterVertically) {
                            Column(Modifier.weight(1f)) {
                                Text(item.name, fontWeight = FontWeight.Medium, maxLines = 1,
                                    overflow = TextOverflow.Ellipsis)
                                Hint(item.pkg)
                            }
                            if (item.pkg == pkg) Glyph(Mark.Check, palette.primary)
                        }
                        HorizontalDivider(color = palette.outlineVariant)
                    }
                }
            }
        } else {
            LazyColumn(Modifier.fillMaxWidth().weight(1f), verticalArrangement = Arrangement.spacedBy(14.dp)) {
                item {
                    ChoiceBar(listOf("域名 / IP", "应用"), if (app) 1 else 0) {
                        app = it == 1
                    }
                }
                item {
                    if (app) {
                        Row(Modifier.panel().clickable { pick(true) }.padding(16.dp),
                            verticalAlignment = Alignment.CenterVertically) {
                            Column(Modifier.weight(1f)) {
                                val found = state.apps.find { it.pkg == pkg }
                                Text(found?.name ?: pkg.ifBlank { "选择应用" }, fontWeight = FontWeight.Medium)
                                if (found != null) Hint(pkg)
                            }
                            Glyph(Mark.Next, palette.onSurfaceVariant)
                        }
                    } else {
                        OutlinedTextField(domain, { domain = it }, modifier = Modifier.fillMaxWidth(),
                            label = { Text("域名或 IP 网段") }, singleLine = true, shape = fieldShape,
                            keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Uri, autoCorrectEnabled = false),
                            placeholder = { Text("*.example.com") })
                    }
                }
                item {
                    ChoiceBar(listOf("直连", "代理"), if (proxy) 1 else 0) { proxy = it == 1 }
                }
                if (original != null) item {
                    TextButton(onClick = { deleting = true }, enabled = enabled) {
                        Glyph(Mark.Trash, palette.error, 17.dp)
                        Spacer(Modifier.width(6.dp))
                        Text("删除规则", color = palette.error)
                    }
                }
            }
            Button(onClick = { commit(Rule(value, proxy, app, original?.enabled ?: true)) },
                enabled = enabled && value.isNotEmpty(),
                modifier = Modifier.fillMaxWidth().heightIn(min = 50.dp), shape = fieldShape) {
                Text("保存", fontSize = 16.sp)
            }
        }
    }
}

@Composable
internal fun AdaptivePage(state: UiState) {
    if (state.adaptive.isEmpty()) {
        Empty(when {
            !state.probes -> "主动探测已关闭，可在首页「诊断与设置」开启"
            state.mode == Mode.RULE -> "暂无分流记录"
            else -> "按规则时自动启用"
        })
        return
    }
    LazyColumn(Modifier.fillMaxSize(), contentPadding = PaddingValues(16.dp),
        verticalArrangement = Arrangement.spacedBy(8.dp)) {
        items(state.adaptive) { row ->
            Text(row, Modifier.panel().padding(16.dp), fontSize = 14.sp, lineHeight = 22.sp)
        }
    }
}
