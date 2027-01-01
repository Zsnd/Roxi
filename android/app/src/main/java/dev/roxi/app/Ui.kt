package dev.roxi.app

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.retain.retain
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

private enum class Page(val title: String, val mark: Mark? = null) {
    Home("首页", Mark.Home), Rules("规则", Mark.Sliders), Flows("连接", Mark.Flows),
    Servers("服务器"), Editor("编辑服务器"), Traffic("流量统计"), Adaptive("自适应分流"), RuleEditor("手动规则"),
    Diagnostics("诊断与设置"), Preview("域名预演")
}

internal val UiState.switching: Boolean
    get() = status == Status.STARTING || status == Status.STOPPING

@Composable
fun RoxiApp(state: UiState, send: (Cmd) -> Unit) = RoxiTheme {
    var page by retain { mutableStateOf(Page.Home) }
    var editRule by retain { mutableStateOf<Rule?>(null) }
    // Never put credentials into Android's saved state or restoration bundle.
    var draft by retain { mutableStateOf(Node()) }
    var original by retain { mutableStateOf<Node?>(null) }
    var wasCurrent by retain { mutableStateOf(false) }
    var fromList by retain { mutableStateOf(false) }
    var imported by retain { mutableStateOf(false) }
    var importSource by retain { mutableStateOf<Cmd?>(null) }
    var awaiting by retain { mutableStateOf<Any?>(null) }
    var pickingApp by retain { mutableStateOf(false) }
    var editorKey by retain { mutableIntStateOf(0) }
    val messages = remember { SnackbarHostState() }
    val currentSend by rememberUpdatedState(send)
    val panel = when (page) {
        Page.Flows -> Cmd.Panel.FLOWS
        Page.Rules, Page.Adaptive -> Cmd.Panel.ADAPTIVE
        else -> Cmd.Panel.BASIC
    }
    LaunchedEffect(panel) { currentSend(panel) }

    fun navigate(destination: Page) {
        if (destination != page) {
            importSource = null
            send(Cmd.CancelImport)
        }
        if (page == Page.Preview && destination != page) send(Cmd.PreviewDomain(""))
        if (page == Page.Editor && destination != page) {
            draft = Node()
            original = null
            imported = false
        }
        pickingApp = false
        page = destination
    }

    fun back() {
        if (awaiting != null) return
        if (pickingApp) pickingApp = false
        else if (page == Page.Editor && fromList) navigate(Page.Servers)
        else navigate(if (page == Page.Adaptive || page == Page.RuleEditor || page == Page.Preview) Page.Rules else Page.Home)
    }

    fun editNode(target: Node?) {
        original = target
        draft = target ?: Node()
        wasCurrent = target === state.node
        fromList = page == Page.Servers
        imported = false
        navigate(Page.Editor)
    }

    fun dispatch(cmd: Cmd) {
        if (awaiting != null) return
        if (cmd == Cmd.ImportLink || cmd == Cmd.ImportYaml || cmd == Cmd.ScanQr || cmd is Cmd.ImportCa)
            importSource = cmd
        if (cmd is Cmd.ServerChange) {
            importSource = null
            send(Cmd.CancelImport)
            awaiting = cmd.ticket
        }
        send(cmd)
    }

    fun edit(rule: Rule?) {
        editRule = rule
        navigate(Page.RuleEditor)
    }

    BackHandler(page != Page.Home) { back() }
    LaunchedEffect(state.draft) {
        state.draft?.let { result ->
            val source = importSource
            importSource = null
            if (source != null && awaiting == null) {
                if (source is Cmd.ImportCa) {
                    draft = draft.copy(ca = result.node.ca)
                } else {
                    if (page != Page.Editor) editNode(null)
                    imported = true
                    draft = result.node
                }
                editorKey++
            }
            currentSend(Cmd.ClearDraft(result))
        }
    }
    LaunchedEffect(state.serverResult) {
        val result = state.serverResult ?: return@LaunchedEffect
        if (awaiting === result.ticket) {
            awaiting = null
            if (result.saved && page == Page.Editor) back()
        }
    }
    LaunchedEffect(state.message) {
        if (state.message.isNotBlank()) {
            messages.showSnackbar(state.message, withDismissAction = true, duration = SnackbarDuration.Short)
            currentSend(Cmd.Dismiss)
        }
    }

    Surface(color = palette.background, contentColor = palette.onSurface, modifier = Modifier.fillMaxSize()) {
        Box(Modifier.fillMaxSize().windowInsetsPadding(WindowInsets.safeDrawing), Alignment.TopCenter) {
            Scaffold(
                modifier = Modifier.widthIn(max = 620.dp).fillMaxSize(),
                containerColor = Color.Transparent,
                contentColor = palette.onSurface,
                contentWindowInsets = WindowInsets(0),
                snackbarHost = { SnackbarHost(messages) },
                bottomBar = { if (page.mark != null) Navigation(page, ::navigate) },
                topBar = {
                    Row(
                        Modifier.fillMaxWidth().padding(horizontal = 12.dp).heightIn(min = 64.dp),
                        verticalAlignment = Alignment.CenterVertically
                    ) {
                        if (page == Page.Home) {
                            Image(painterResource(R.drawable.roxi), null,
                                Modifier.padding(start = 4.dp, end = 7.dp).size(36.dp))
                            // Center the wordmark as one unit, sharing only its internal text baseline.
                            Row {
                                Text("Ro", fontSize = 27.sp, fontWeight = FontWeight.ExtraBold,
                                    modifier = Modifier.alignByBaseline(), letterSpacing = (-1).sp)
                                Text("xi", fontSize = 27.sp, fontWeight = FontWeight.ExtraBold,
                                    modifier = Modifier.alignByBaseline(), color = palette.primary, letterSpacing = (-1).sp)
                                Hint("v" + BuildConfig.VERSION_NAME, Modifier.padding(start = 7.dp).alignByBaseline())
                            }
                            Spacer(Modifier.weight(1f))
                            TextButton(onClick = { navigate(Page.Diagnostics) }) { Text("诊断与设置") }
                        } else {
                            if (page.mark == null) Tool(Mark.Back, "返回", awaiting == null, palette.onSurface) { back() }
                            else Spacer(Modifier.width(8.dp))
                            Title(when {
                                pickingApp -> "选择应用"
                                page == Page.RuleEditor && editRule == null -> "添加规则"
                                page == Page.Editor && original == null -> "添加服务器"
                                else -> page.title
                            })
                            when (page) {
                                Page.Servers -> TextButton(onClick = { editNode(null) },
                                    enabled = !state.switching && awaiting == null && state.backups.size < MAX_SERVERS - 1) {
                                    Glyph(Mark.Add, side = 18.dp)
                                    Text("添加")
                                }
                                Page.Rules -> if (state.rules.isNotEmpty()) {
                                    Tool(Mark.Add, "添加规则", !state.switching) { edit(null) }
                                }
                                Page.Flows -> Tool(Mark.Trash, "清空连接记录", state.flows.isNotEmpty()) {
                                    send(Cmd.ClearFlows)
                                }
                                else -> Unit
                            }
                        }
                    }
                }
            ) { insets ->
                Box(Modifier.padding(insets).fillMaxSize()) {
                    when (page) {
                        Page.Home -> HomePage(state, ::dispatch, {
                            if (state.node == null) editNode(null) else navigate(Page.Servers)
                        }) { navigate(Page.Traffic) }
                        Page.Servers -> ServersPage(state, awaiting != null, ::dispatch, ::editNode)
                        Page.Traffic -> TrafficPage(state)
                        Page.Flows -> FlowsPage(state, send)
                        Page.Adaptive -> AdaptivePage(state)
                        Page.Rules -> RulesPage(state, send, ::edit, { navigate(Page.Preview) }) { navigate(Page.Adaptive) }
                        Page.Diagnostics -> DiagnosticsPage(state, send)
                        Page.Preview -> PreviewPage(state, send)
                        Page.RuleEditor -> RuleEditor(state, send, editRule, pickingApp, { pickingApp = it }, ::back)
                        Page.Editor -> key(editorKey) {
                            NodeEditor(state, draft, original, imported, awaiting != null,
                                state.editTarget(original, wasCurrent), { if (awaiting == null) draft = it }, ::dispatch) { start ->
                                dispatch(Cmd.Save(draft, original, start, state.serverRevision))
                            }
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun Navigation(current: Page, go: (Page) -> Unit) {
    Column(Modifier.fillMaxWidth().background(palette.surface)) {
        HorizontalDivider(color = palette.outlineVariant)
        Row(Modifier.fillMaxWidth().selectableGroup().padding(vertical = 6.dp)) {
            for (entry in listOf(Page.Home, Page.Rules, Page.Flows)) {
                val selected = current == entry
                val tint = if (selected) palette.primary else palette.onSurfaceVariant
                var focused by remember(entry) { mutableStateOf(false) }
                Column(
                    Modifier.weight(1f).clip(fieldShape)
                        .onFocusChanged { focused = it.isFocused }
                        .selectable(selected, interactionSource = null, indication = null, role = Role.Tab) { go(entry) }
                        .padding(vertical = 2.dp),
                    horizontalAlignment = Alignment.CenterHorizontally,
                    verticalArrangement = Arrangement.spacedBy(2.dp)
                ) {
                    Box(Modifier.size(60.dp, 32.dp)
                        .then(if (focused) Modifier.border(2.dp, palette.primary, CircleShape) else Modifier)
                        .background(if (selected) palette.primaryContainer else Color.Transparent, CircleShape),
                        contentAlignment = Alignment.Center) {
                        Glyph(requireNotNull(entry.mark), tint)
                    }
                    Text(entry.title, color = tint, fontSize = 12.sp, lineHeight = 17.sp,
                        fontWeight = if (selected) FontWeight.Bold else FontWeight.Medium)
                }
            }
        }
    }
}
