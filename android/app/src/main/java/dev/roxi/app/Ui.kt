package dev.roxi.app

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.retain.retain
import androidx.compose.runtime.saveable.rememberSaveableStateHolder
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.unit.dp

internal enum class Page(val title: String) {
    Home("Roxi"), Servers("服务器"), Editor("编辑服务器"), Traffic("流量统计"),
    Routing("分流模式"), Rules("自定义规则"), RuleEditor("编辑规则"), Preview("域名预演"),
    Library("规则库"), Adaptive("自适应分流"), Settings("设置"), Advanced("高级设置"),
    About("关于 Roxi"), Licenses("开源许可"), Troubleshoot("排查问题"), Check("检查连接"),
    Diagnosis("详细诊断"), Events("最近异常"), Flows("连接记录"), FlowDetail("连接详情")
}

internal val UiState.switching: Boolean
    get() = status == Status.STARTING || status == Status.STOPPING

// A foreground probe skips DNS. Keep one manual request across both diagnostic
// screens until the VPN and the probe settle. Return true only while queued.
internal fun UiState.dispatchPendingCheck(page: Page, requested: Boolean, send: (Cmd) -> Unit): Boolean {
    if (!requested || (page != Page.Check && page != Page.Diagnosis)) return false
    if (switching || testing || node == null) return true
    send(Cmd.Test)
    return false
}

@Composable
fun RoxiApp(
    state: UiState, send: (Cmd) -> Unit,
    consentDenied: Boolean = false, dismissConsent: () -> Unit = {}
) = RoxiTheme {
    // Return to the calling screen even when a diagnostic opens a server or a rule.
    val pages = retain { mutableStateListOf(Page.Home) }
    val page = pages.last()
    val flowState = rememberSaveableStateHolder()
    val flowSearch = retain { mutableStateOf("") }
    var selectedFlow by retain { mutableStateOf<Flow?>(null) }
    var ruleSeed by retain { mutableStateOf<Rule?>(null) }
    var certificate by retain { mutableStateOf(false) }
    var importedCa by retain { mutableStateOf<String?>(null) }
    var editRule by retain { mutableStateOf<Rule?>(null) }
    // Never put credentials into Android's saved state or restoration bundle.
    var draft by retain { mutableStateOf(Node()) }
    var original by retain { mutableStateOf<Node?>(null) }
    var wasCurrent by retain { mutableStateOf(false) }
    var imported by retain { mutableStateOf(false) }
    var importSource by retain { mutableStateOf<Cmd?>(null) }
    var awaiting by retain { mutableStateOf<Any?>(null) }
    var startAfterSave by retain { mutableStateOf(false) }
    var pickingApp by retain { mutableStateOf(false) }
    var editorKey by retain { mutableIntStateOf(0) }
    val messages = remember { SnackbarHostState() }
    var checkRequested by retain { mutableStateOf(false) }
    val currentSend by rememberUpdatedState(send)
    val panel = when (page) {
        Page.Flows, Page.FlowDetail -> Cmd.Panel.FLOWS
        Page.Adaptive -> Cmd.Panel.ADAPTIVE
        else -> Cmd.Panel.BASIC
    }
    LaunchedEffect(panel) { currentSend(panel) }

    fun cancelImport() {
        importSource = null
        send(Cmd.CancelImport)
    }

    fun openCertificate(open: Boolean) {
        cancelImport()
        importedCa = null
        certificate = open
    }

    fun navigate(destination: Page) {
        if (destination == pages.last() || awaiting != null) return
        if (pages.last() in listOf(Page.Home, Page.Servers, Page.Editor)) cancelImport()
        pages.add(destination)
    }

    fun back() {
        if (awaiting != null || pages.size == 1) return
        if (pickingApp) { pickingApp = false; return }
        if (certificate) { openCertificate(false); return }
        when (pages.removeAt(pages.lastIndex)) {
            Page.Editor -> {
                cancelImport()
                draft = Node()
                original = null
                imported = false
                importedCa = null
            }
            Page.Preview -> send(Cmd.PreviewDomain(""))
            Page.RuleEditor -> { editRule = null; ruleSeed = null }
            Page.FlowDetail -> selectedFlow = null
            Page.Flows -> { flowSearch.value = ""; flowState.removeState(Page.Flows.name) }
            Page.Servers -> cancelImport()
            else -> Unit
        }
    }

    fun editNode(target: Node?) {
        original = target
        draft = target ?: Node()
        wasCurrent = target === state.node
        imported = false
        navigate(Page.Editor)
    }

    fun checkConnection() {
        checkRequested = true
        navigate(Page.Check)
    }

    fun dispatch(cmd: Cmd) {
        if (awaiting != null) return
        if (cmd == Cmd.ImportLink || cmd == Cmd.ImportYaml || cmd == Cmd.ScanQr || cmd is Cmd.ImportCa)
            importSource = cmd
        if (cmd is Cmd.ServerChange) {
            importSource = null
            send(Cmd.CancelImport)
            startAfterSave = cmd is Cmd.Save && cmd.start
            awaiting = cmd.ticket
        }
        send(cmd)
    }

    fun edit(rule: Rule?, seed: Rule? = null) {
        editRule = rule
        ruleSeed = seed
        navigate(Page.RuleEditor)
    }

    BackHandler(page != Page.Home) { back() }
    LaunchedEffect(page, state.status, state.testing, state.node != null, checkRequested) {
        checkRequested = state.dispatchPendingCheck(page, checkRequested, currentSend)
    }
    LaunchedEffect(state.draft) {
        state.draft?.let { result ->
            val source = importSource
            importSource = null
            if (source != null && awaiting == null) {
                if (source is Cmd.ImportCa) {
                    if (certificate) importedCa = result.node.ca
                    else draft = draft.copy(ca = result.node.ca)
                } else {
                    if (page != Page.Editor) editNode(null)
                    imported = true
                    draft = result.node
                    editorKey++
                }
            }
            currentSend(Cmd.ClearDraft(result))
        }
    }
    LaunchedEffect(state.serverResult) {
        val result = state.serverResult ?: return@LaunchedEffect
        if (awaiting === result.ticket) {
            awaiting = null
            if (result.saved && page == Page.Editor) {
                back()
                if (startAfterSave) while (pages.size > 1) back()
            }
            startAfterSave = false
        }
    }
    LaunchedEffect(state.message) {
        if (state.message.isNotBlank()) {
            messages.showSnackbar(state.message, withDismissAction = true, duration = SnackbarDuration.Short)
            currentSend(Cmd.Dismiss)
        }
    }

    val scene = when (page) {
        Page.Home -> state.homeStatus(consentDenied).scene
        Page.Servers -> if (state.node == null) Scene.Welcome else Scene.Rest
        Page.Routing, Page.Settings, Page.About -> Scene.Rest
        Page.Troubleshoot -> Scene.Inspect
        else -> null
    }
    Surface(color = palette.background, contentColor = palette.onSurface, modifier = Modifier.fillMaxSize()) {
        val safe = WindowInsets.safeDrawing
        BoxWithConstraints(Modifier.fillMaxSize()
            .windowInsetsPadding(safe.only(WindowInsetsSides.Horizontal + WindowInsetsSides.Bottom)),
            Alignment.TopCenter) {
            val tallHeader = page == Page.Home && maxHeight - safe.asPaddingValues().calculateTopPadding() >= 740.dp
            Scaffold(
                modifier = Modifier.widthIn(max = 620.dp).fillMaxSize(),
                containerColor = Color.Transparent,
                contentColor = palette.onSurface, contentWindowInsets = WindowInsets(0),
                snackbarHost = { SnackbarHost(messages) },
                topBar = {
                    val home = page == Page.Home
                    Row(Modifier.fillMaxWidth().windowInsetsPadding(safe.only(WindowInsetsSides.Top))
                        .padding(horizontal = if (home) 14.dp else 10.dp)
                        .heightIn(min = if (tallHeader) 72.dp else 64.dp),
                        verticalAlignment = Alignment.CenterVertically) {
                        if (page == Page.Home) {
                            Spacer(Modifier.width(12.dp))
                            Wordmark()
                            Spacer(Modifier.weight(1f))
                            Tool(Mark.Gear, "设置") { navigate(Page.Settings) }
                        } else {
                            Tool(Mark.Back, "返回", awaiting == null) { back() }
                            Spacer(Modifier.width(5.dp))
                            Title(when {
                                certificate -> "证书验证"
                                pickingApp -> "选择应用"
                                page == Page.RuleEditor && editRule == null -> "添加规则"
                                page == Page.Editor && imported -> "确认服务器"
                                page == Page.Editor && original == null -> "添加服务器"
                                else -> page.title
                            })
                            when (page) {
                                Page.Servers -> Tool(Mark.Add, "添加服务器",
                                    !state.switching && awaiting == null && state.backups.size < MAX_SERVERS - 1) {
                                    editNode(null)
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
                val content: @Composable (Boolean) -> Unit = { compact ->
                    when (page) {
                        Page.Home -> HomePage(state, ::dispatch, consentDenied, dismissConsent, compact,
                            { if (state.node == null) editNode(null) else navigate(Page.Servers) },
                            { navigate(Page.Routing) }, { navigate(Page.Troubleshoot) }, ::checkConnection)
                        Page.Servers -> ServersPage(state, awaiting != null, ::dispatch, ::editNode)
                        Page.Editor -> key(editorKey) {
                            NodeEditor(state, draft, original, imported, awaiting != null,
                                state.editTarget(original, wasCurrent), { if (awaiting == null) draft = it },
                                ::dispatch, certificate, importedCa, ::openCertificate) { start ->
                                dispatch(Cmd.Save(draft, original, start, state.serverRevision))
                            }
                        }
                        Page.Routing -> RoutingPage(state, send, { navigate(Page.Rules) },
                            { navigate(Page.Library) }, { navigate(Page.Preview) })
                        Page.Rules -> RulesPage(state, send) { edit(it) }
                        Page.Library -> LibraryPage(state, send) { navigate(Page.Adaptive) }
                        Page.Adaptive -> AdaptivePage(state)
                        Page.Preview -> PreviewPage(state, send)
                        Page.RuleEditor -> RuleEditor(state, send, editRule, pickingApp, { pickingApp = it }, ::back, ruleSeed)
                        Page.Settings -> SettingsPage(state, send, { navigate(Page.Traffic) },
                            { navigate(Page.Advanced) }, { navigate(Page.Troubleshoot) }, { navigate(Page.About) })
                        Page.Advanced -> AdvancedPage(state, send) { navigate(Page.Servers) }
                        Page.About -> AboutPage { navigate(Page.Licenses) }
                        Page.Licenses -> LicensePage()
                        Page.Traffic -> TrafficPage(state)
                        Page.Troubleshoot -> TroubleshootPage(state, ::checkConnection,
                            { navigate(Page.Flows) }, { navigate(Page.Events) })
                        Page.Check -> CheckPage(state, send, checkRequested,
                            { navigate(Page.Servers) }, { navigate(Page.Diagnosis) })
                        Page.Diagnosis -> DiagnosisPage(state, send, checkRequested)
                        Page.Events -> EventsPage(state, send)
                        Page.Flows -> flowState.SaveableStateProvider(Page.Flows.name) {
                            FlowsPage(state, send, flowSearch) { selectedFlow = it; navigate(Page.FlowDetail) }
                        }
                        Page.FlowDetail -> selectedFlow?.let { selected ->
                            FlowDetailPage(selected, state) { rule ->
                                if (rule in state.rules) edit(rule) else edit(null, rule)
                            }
                        }
                    }
                }
                if (scene == null) {
                    Box(Modifier.padding(insets).fillMaxSize()) { content(false) }
                } else key(page) {
                    IllustratedPage(scene, insets, page == Page.Home, content)
                }
            }
        }
    }
}
