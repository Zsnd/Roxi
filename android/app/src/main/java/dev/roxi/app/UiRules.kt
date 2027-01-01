package dev.roxi.app

import android.util.LruCache
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.retain.retain
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.drawscope.clipRect
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.core.graphics.drawable.toBitmap
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext

// Rules and installed apps can span many screens. Draw one continuous card
// around each lazy group without composing all the rows at once.
@Composable
private fun Modifier.groupRow(index: Int, count: Int): Modifier {
    val first = index == 0
    val last = index == count - 1
    val top = if (first) 20.dp else 0.dp
    val bottom = if (last) 20.dp else 0.dp
    val outline = palette.outlineVariant
    return fillMaxWidth().clip(RoundedCornerShape(top, top, bottom, bottom))
        .background(palette.surface).drawBehind {
            val stroke = 1.dp.toPx()
            val radius = 20.dp.toPx()
            val y = if (first) stroke / 2 else -radius
            val end = if (last) size.height - stroke / 2 else size.height + radius
            clipRect {
                drawRoundRect(outline, Offset(stroke / 2, y), Size(size.width - stroke, end - y),
                    CornerRadius(radius), style = Stroke(stroke))
                if (!last) {
                    val inset = 12.dp.toPx()
                    drawLine(outline, Offset(inset, size.height - stroke / 2),
                        Offset(size.width - inset, size.height - stroke / 2), stroke)
                }
            }
        }
}

@Composable
internal fun RulesPage(state: UiState, send: (Cmd) -> Unit, edit: (Rule?) -> Unit) {
    var query by remember { mutableStateOf("") }
    val apps = remember(state.apps) { state.apps.associate { it.pkg to it.name } }
    val nameCounts = remember(apps) { apps.values.groupingBy { it }.eachCount() }
    LaunchedEffect(state.rules) {
        if (!state.appsLoaded && state.rules.any { it.isApp }) send(Cmd.Apps)
    }
    val groups = remember(state.rules, apps, query) {
        val text = query.trim()
        val (active, inactive) = state.rules.withIndex().filter { (_, rule) ->
            rule.value.contains(text, true) || (rule.isApp && apps[rule.value]?.contains(text, true) == true)
        }.partition { it.value.enabled }
        listOf("已启用" to active, "已停用" to inactive).filter { it.second.isNotEmpty() }
    }
    Column(Modifier.fillMaxSize().padding(horizontal = 16.dp, vertical = 12.dp)) {
        Search(query, "搜索域名、IP 或应用") { query = it }
        LazyColumn(Modifier.fillMaxWidth().weight(1f), contentPadding = PaddingValues(vertical = 12.dp)) {
            if (state.mode != Mode.RULE) item {
                RoutingNote("当前为${state.mode.title}，切回「按规则」后，只有已启用的规则对新连接生效")
            }
            if (groups.isEmpty()) item {
                Empty(if (state.rules.isEmpty()) "暂无自定义规则" else "未找到匹配的规则")
            }
            for ((title, rules) in groups) {
                item { SectionHeading(title, Modifier.padding(start = 6.dp, top = 12.dp, bottom = 12.dp)) }
                // Disabled duplicates are valid. Keep the source position across searches and grouping.
                itemsIndexed(rules, key = { _, (sourceIndex, rule) ->
                    "rule:$sourceIndex:${rule.isApp}:${rule.value}"
                }) { index, (_, rule) ->
                    val name = if (rule.isApp) apps[rule.value] else null
                    val label = name ?: rule.value
                    val duplicateName = name != null && nameCounts.getValue(name) > 1
                    Row(Modifier.groupRow(index, rules.size).clickable(enabled = !state.switching) { edit(rule) }
                        .heightIn(min = 80.dp).padding(horizontal = 16.dp, vertical = 10.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(14.dp)) {
                        Glyph(if (rule.isApp) Mark.Apps else Mark.Globe, ink, 29.dp)
                        Column(Modifier.weight(1f)) {
                            Text(label, fontSize = 18.sp, lineHeight = 23.sp, fontWeight = FontWeight.SemiBold,
                                maxLines = 2, overflow = TextOverflow.Ellipsis)
                            if (duplicateName) Text(rule.value, fontSize = 14.sp, lineHeight = 19.sp,
                                color = palette.onSurfaceVariant)
                            Text(if (rule.proxy) "代理" else "直连", fontSize = 16.sp, lineHeight = 22.sp,
                                color = if (rule.proxy) palette.primary else palette.onSurfaceVariant)
                        }
                        Switch(checked = rule.enabled, enabled = !state.switching,
                            modifier = Modifier.semantics {
                                contentDescription = if (name == null) "启用 $label" else "启用 $label（${rule.value}）"
                            },
                            onCheckedChange = { send(Cmd.EnableRule(rule, it)) })
                    }
                }
            }
            if (state.mode == Mode.RULE) item {
                Spacer(Modifier.height(16.dp))
                RoutingNote("规则只对新连接生效")
            }
        }
        ActionButton("添加规则", { edit(null) }, enabled = !state.switching, mark = Mark.Add)
    }
}

@Composable
internal fun RuleEditor(
    state: UiState, send: (Cmd) -> Unit, original: Rule?, picking: Boolean,
    pick: (Boolean) -> Unit, back: () -> Unit, seed: Rule? = null
) {
    val initial = original ?: seed
    var app by retain { mutableStateOf(initial?.isApp == true) }
    var domain by retain { mutableStateOf(initial?.takeUnless { it.isApp }?.value.orEmpty()) }
    var pkg by retain { mutableStateOf(initial?.takeIf { it.isApp }?.value.orEmpty()) }
    var proxy by retain { mutableStateOf(initial?.proxy ?: false) }
    var deleting by remember { mutableStateOf(false) }
    var submitted by retain { mutableStateOf<Cmd.EditRule?>(null) }
    val icons = remember(state.apps, LocalDensity.current.density) { LruCache<String, ImageBitmap>(64) }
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
    if (picking) {
        AppPicker(state, pkg, icons) {
            pkg = it
            pick(false)
        }
        return
    }
    Column(Modifier.fillMaxSize().padding(horizontal = 16.dp, vertical = 12.dp)) {
        LazyColumn(Modifier.fillMaxWidth().weight(1f), contentPadding = PaddingValues(bottom = 12.dp)) {
            item {
                SectionHeading("匹配对象", Modifier.padding(start = 4.dp, bottom = 14.dp))
                ChoiceBar(listOf("域名 / IP", "应用"), if (app) 1 else 0, enabled = enabled) {
                    app = it == 1
                }
                Spacer(Modifier.height(16.dp))
            }
            item {
                if (app) {
                    Row(Modifier.panel().clickable(enabled) { pick(true) }.padding(16.dp),
                        horizontalArrangement = Arrangement.spacedBy(14.dp),
                        verticalAlignment = Alignment.CenterVertically) {
                        val found = state.apps.find { it.pkg == pkg }
                        if (found != null) InstalledAppIcon(found.pkg, icons) else Glyph(Mark.Apps, ink, 26.dp)
                        Column(Modifier.weight(1f)) {
                            Text(found?.name ?: pkg.ifBlank { "选择应用" }, fontSize = 18.sp,
                                fontWeight = FontWeight.SemiBold)
                            if (found != null) Hint(pkg)
                        }
                        Glyph(Mark.Next, ink)
                    }
                } else {
                    Column(Modifier.panel().padding(13.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                        Text("域名或 IP", fontSize = 16.sp, fontWeight = FontWeight.Medium)
                        OutlinedTextField(domain, { domain = it }, modifier = Modifier.fillMaxWidth()
                            .semantics { contentDescription = "域名或 IP 网段" },
                            singleLine = true, shape = RoundedCornerShape(11.dp), enabled = enabled,
                            textStyle = LocalTextStyle.current.copy(fontSize = 19.sp),
                            keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Uri, autoCorrectEnabled = false),
                            placeholder = { Text("*.example.com") },
                            trailingIcon = if (domain.isEmpty()) null else {
                                { Tool(Mark.Cross, "清空地址", enabled, palette.onSurfaceVariant) { domain = "" } }
                            })
                        Text(matchHint(value), fontSize = 14.sp, lineHeight = 19.sp, color = palette.onSurfaceVariant)
                    }
                }
            }
            item {
                SectionHeading("使用出口", Modifier.padding(start = 4.dp, top = 20.dp, bottom = 12.dp))
                Column(Modifier.panel().selectableGroup()) {
                    for (viaProxy in listOf(true, false)) {
                        if (!viaProxy) PanelLine()
                        Row(Modifier.fillMaxWidth().selectable(proxy == viaProxy, enabled, Role.RadioButton) {
                            proxy = viaProxy
                        }.heightIn(min = 58.dp).padding(horizontal = 20.dp, vertical = 10.dp),
                            horizontalArrangement = Arrangement.spacedBy(16.dp),
                            verticalAlignment = Alignment.CenterVertically) {
                            Glyph(if (viaProxy) Mark.Proxy else Mark.Forward, ink, 27.dp)
                            Text(if (viaProxy) "代理" else "直连", Modifier.weight(1f), fontSize = 18.sp,
                                fontWeight = FontWeight.Medium)
                            RouteRadio(proxy == viaProxy, enabled)
                        }
                    }
                }
                Spacer(Modifier.height(14.dp))
                val effect = when {
                    original?.enabled == false && state.mode != Mode.RULE ->
                        "规则已停用，当前为${state.mode.title}。请启用规则并切回「按规则」，仅对新连接生效"
                    state.mode != Mode.RULE -> "当前为${state.mode.title}，切回「按规则」后仅对新连接生效"
                    original?.enabled == false -> "规则已停用，启用后仅对新连接生效"
                    else -> "仅对新连接生效"
                }
                RoutingNote(if (proxy) effect else "直连时，网站可看到你的公网 IP\n$effect")
            }
            if (original != null) item {
                TextButton(onClick = { deleting = true }, enabled = enabled) {
                    Glyph(Mark.Trash, palette.error, 17.dp)
                    Spacer(Modifier.width(6.dp))
                    Text("删除规则", color = palette.error)
                }
            }
        }
        ActionButton("保存规则", { commit(Rule(value, proxy, app, original?.enabled ?: true)) },
            enabled = enabled && value.isNotEmpty())
    }
}

private fun matchHint(value: String) = when {
    value.isBlank() -> "支持域名、IP 和网段"
    value.startsWith("+.") || value.startsWith('.') -> "匹配这个域名及其子域名"
    '*' in value || '?' in value -> "按通配符匹配域名"
    '/' in value -> "匹配这个 IP 网段"
    ':' in value || value.all { it.isDigit() || it == '.' } -> "只匹配这个 IP"
    else -> "只匹配这个域名"
}

@Composable
private fun AppPicker(state: UiState, initial: String, icons: LruCache<String, ImageBitmap>, confirm: (String) -> Unit) {
    var query by retain { mutableStateOf("") }
    var selected by retain { mutableStateOf(initial) }
    val selectedApp = remember(state.apps, state.appsLoaded, selected) {
        if (state.appsLoaded) state.apps.find { it.pkg == selected } else null
    }
    val matches = remember(state.apps, query) {
        val needle = query.trim()
        state.apps.filter { it.pkg.contains(needle, true) || it.name.contains(needle, true) }
    }
    Column(Modifier.fillMaxSize().padding(horizontal = 16.dp, vertical = 12.dp)) {
        Search(query, "搜索应用或包名") { query = it }
        LazyColumn(Modifier.fillMaxWidth().weight(1f).selectableGroup(), contentPadding = PaddingValues(vertical = 22.dp)) {
            when {
                !state.appsLoaded -> item {
                    Box(Modifier.fillMaxWidth().padding(32.dp), Alignment.Center) { CircularProgressIndicator() }
                }
                matches.isEmpty() -> item { Empty("未找到应用") }
                else -> itemsIndexed(matches, key = { _, app -> app.pkg }) { index, app ->
                    Row(Modifier.groupRow(index, matches.size)
                        .selectable(app.pkg == selected, role = Role.RadioButton) { selected = app.pkg }
                        .heightIn(min = 76.dp).padding(horizontal = 16.dp, vertical = 12.dp),
                        horizontalArrangement = Arrangement.spacedBy(14.dp),
                        verticalAlignment = Alignment.CenterVertically) {
                        InstalledAppIcon(app.pkg, icons)
                        Column(Modifier.weight(1f)) {
                            Text(app.name, fontSize = 18.sp, fontWeight = FontWeight.SemiBold,
                                maxLines = 1, overflow = TextOverflow.Ellipsis)
                            Text(app.pkg, fontSize = 14.sp, lineHeight = 19.sp, color = palette.onSurfaceVariant)
                        }
                        if (app.pkg == selected) Box(Modifier.size(27.dp).background(palette.primary, CircleShape),
                            contentAlignment = Alignment.Center) {
                            Glyph(Mark.Check, palette.onPrimary, 21.dp)
                        }
                    }
                }
            }
        }
        if (selectedApp != null && selectedApp !in matches) {
            Text("已选 ${selectedApp.name}", fontSize = 16.sp, fontWeight = FontWeight.SemiBold,
                maxLines = 1, overflow = TextOverflow.Ellipsis)
            Text(selectedApp.pkg, Modifier.padding(bottom = 12.dp), fontSize = 14.sp,
                lineHeight = 19.sp, color = palette.onSurfaceVariant)
        }
        ActionButton("确认选择", { confirm(selected) }, enabled = !state.switching && selectedApp != null)
    }
}

@Composable
private fun InstalledAppIcon(pkg: String, icons: LruCache<String, ImageBitmap>) {
    val manager = LocalContext.current.packageManager
    val px = with(LocalDensity.current) { 44.dp.roundToPx() }
    key(pkg, px, icons) {
        val icon by produceState<ImageBitmap?>(icons.get(pkg)) {
            if (value == null) value = withContext(Dispatchers.IO) {
                runCatching { manager.getApplicationIcon(pkg).toBitmap(px, px).asImageBitmap() }.getOrNull()
                    ?.also { icons.put(pkg, it) }
            }
        }
        val bitmap = icon
        Box(Modifier.size(44.dp).clip(RoundedCornerShape(10.dp)), contentAlignment = Alignment.Center) {
            if (bitmap == null) Glyph(Mark.Apps, ink, 26.dp)
            else Image(bitmap, null, Modifier.fillMaxSize())
        }
    }
}

@Composable
internal fun AdaptivePage(state: UiState) {
    if (state.adaptive.isEmpty()) {
        Empty(when {
            !state.probes -> "主动探测已关闭，可在设置中开启"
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
