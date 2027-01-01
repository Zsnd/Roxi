package dev.roxi.app

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

@Composable
internal fun ServersPage(state: UiState, pending: Boolean, send: (Cmd) -> Unit, edit: (Node?) -> Unit) {
    val enabled = !pending && !state.switching
    val revision = state.serverRevision
    val full = state.backups.size >= MAX_SERVERS - 1
    var deleting by remember(revision) { mutableStateOf<Node?>(null) }
    var selecting by remember(revision, state.status) { mutableStateOf<Node?>(null) }

    deleting?.let { node ->
        val reason = when {
            node != state.node -> null
            state.backups.isNotEmpty() -> "请先切换到其他服务器，再删除这台服务器。"
            state.status != Status.STOPPED -> "请先停止 VPN，再删除最后一台服务器。"
            else -> null
        }
        AlertDialog(onDismissRequest = { deleting = null },
            title = { Text(if (reason == null) "删除服务器？" else "当前服务器正在使用") },
            text = { Text(reason ?: "将从本机删除「${node.confirmationLabel}」及其连接配置。") },
            confirmButton = {
                if (reason == null) TextButton(onClick = {
                    deleting = null
                    send(Cmd.DeleteServer(node, revision))
                }, enabled = enabled) { Text("删除", color = palette.error) }
                else TextButton(onClick = { deleting = null }) { Text("知道了") }
            },
            dismissButton = { if (reason == null) TextButton(onClick = { deleting = null }) { Text("取消") } })
    }
    val current = state.node
    if (current != null) selecting?.let { node ->
        SwitchSheet(current, node, enabled, { selecting = null }) {
            selecting = null
            send(Cmd.SelectServer(node, revision))
        }
    }
    Column(Modifier.padding(horizontal = 16.dp).padding(bottom = 24.dp)) content@{
        if (current == null) {
            SectionHeading("添加第一台服务器", Modifier.padding(start = 4.dp, top = 18.dp, bottom = 10.dp))
            ImportButtons(Modifier.padding(bottom = 12.dp), send, enabled)
            Column(Modifier.panel()) { MenuRow(Mark.Edit, "手动填写", enabled = enabled) { edit(null) } }
            return@content
        }
        SectionHeading("当前服务器", Modifier.padding(start = 4.dp, top = 18.dp, bottom = 10.dp))
        Column(Modifier.panel()) {
            ServerRow(current, enabled, { edit(current) }, { deleting = current })
        }
        SectionHeading("备用服务器", Modifier.padding(start = 4.dp, top = 22.dp, bottom = 10.dp))
        Column(Modifier.panel()) {
            if (state.backups.isEmpty()) {
                MenuRow(Mark.Add, "添加备用服务器", enabled = enabled) { edit(null) }
            }
            state.backups.forEachIndexed { index, node ->
                if (index > 0) PanelLine()
                ServerRow(node, enabled, { edit(node) }, { deleting = node }) {
                    if (state.status == Status.RUNNING) selecting = node
                    else send(Cmd.SelectServer(node, revision))
                }
            }
        }
        if (full) Hint("已保存 $MAX_SERVERS 台服务器，删除后可继续添加", Modifier.padding(top = 8.dp))
        Spacer(Modifier.height(18.dp))
        Column(Modifier.panel().padding(horizontal = 18.dp, vertical = 12.dp)) {
            val detail = when {
                state.backups.isEmpty() -> "添加备用服务器后可开启。"
                !state.probes -> "主动探测已关闭，自动切换暂停。"
                state.mode == Mode.DIRECT -> "全部直连模式下暂停自动切换。"
                else -> "当前服务器持续不可用时，按顺序尝试备用服务器。不会自动切回。"
            }
            Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                Text("自动切换服务器", Modifier.weight(1f), fontSize = 18.sp, fontWeight = FontWeight.Bold)
                Switch(state.autoSwitch, { send(Cmd.AutoSwitch(it, revision)) },
                    enabled = enabled && state.backups.isNotEmpty())
            }
            Text(detail, fontSize = 14.sp, lineHeight = 20.sp, color = palette.onSurfaceVariant)
        }
    }
}

@Composable
internal fun ServerCheck(modifier: Modifier = Modifier) {
    Box(modifier.size(24.dp).background(palette.primary, CircleShape), contentAlignment = Alignment.Center) {
        Glyph(Mark.Check, palette.onPrimary, 17.dp)
    }
}

@Composable
private fun ServerRow(node: Node, enabled: Boolean, edit: () -> Unit, delete: () -> Unit,
                      select: (() -> Unit)? = null) {
    var menu by remember(node, enabled) { mutableStateOf(false) }
    Row(Modifier.fillMaxWidth().clickable(enabled = enabled, onClick = edit)
        .heightIn(min = 76.dp).padding(start = 16.dp, end = 4.dp, top = 8.dp, bottom = 8.dp),
        verticalAlignment = Alignment.CenterVertically) {
        Glyph(Mark.Server, ink, 31.dp)
        Spacer(Modifier.width(15.dp))
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Text(node.name.ifBlank { node.host }, fontSize = 18.sp, fontWeight = FontWeight.Bold,
                maxLines = 1, overflow = TextOverflow.Ellipsis)
            Text(if (node.port == "443") node.host else node.endpoint, fontSize = 14.sp,
                color = palette.onSurfaceVariant, maxLines = 1, overflow = TextOverflow.Ellipsis)
        }
        if (select != null) {
            TextButton(onClick = select, enabled = enabled, contentPadding = PaddingValues(horizontal = 8.dp)) {
                Text("切换", fontWeight = FontWeight.SemiBold, fontSize = 17.sp)
            }
        } else ServerCheck(Modifier.padding(horizontal = 12.dp))
        Box {
            Tool(if (select == null) Mark.Edit else Mark.More, "管理服务器", enabled, ink) { menu = true }
            DropdownMenu(expanded = menu, onDismissRequest = { menu = false }) {
                DropdownMenuItem(text = { Text("编辑") }, onClick = { menu = false; edit() },
                    leadingIcon = { Glyph(Mark.Edit, ink) })
                DropdownMenuItem(text = { Text("删除", color = palette.error) }, onClick = { menu = false; delete() },
                    leadingIcon = { Glyph(Mark.Trash, palette.error) })
            }
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun SwitchSheet(current: Node, next: Node, enabled: Boolean, dismiss: () -> Unit, select: () -> Unit) {
    ModalBottomSheet(onDismissRequest = dismiss, containerColor = palette.surface,
        sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)) {
        Column(Modifier.fillMaxWidth().verticalScroll(rememberScrollState())
            .padding(horizontal = 16.dp).padding(bottom = 18.dp)) {
            Text("切换服务器？", Modifier.padding(horizontal = 10.dp),
                fontSize = 27.sp, fontWeight = FontWeight.Bold, color = ink)
            Row(Modifier.padding(horizontal = 10.dp, vertical = 14.dp), verticalAlignment = Alignment.CenterVertically) {
                for ((index, server) in listOf(current, next).withIndex()) {
                    if (index > 0) {
                        Spacer(Modifier.width(10.dp))
                        Glyph(Mark.Forward, palette.primary, 26.dp)
                        Spacer(Modifier.width(10.dp))
                    }
                    Column(Modifier.weight(1f)) {
                        Text(server.name.ifBlank { server.host }, fontWeight = FontWeight.Bold, fontSize = 22.sp)
                        Text(server.endpoint, color = palette.onSurfaceVariant, fontSize = 13.sp)
                    }
                }
            }
            Row(Modifier.padding(horizontal = 10.dp), verticalAlignment = Alignment.CenterVertically) {
                Glyph(Mark.Alert, warningInk, 23.dp)
                Spacer(Modifier.width(8.dp))
                Text("现有连接可能短暂中断，原服务器保留为备用。", color = palette.onSurfaceVariant, fontSize = 16.sp)
            }
            Spacer(Modifier.height(24.dp))
            ActionButton("确认切换", select, enabled = enabled)
            TextButton(onClick = dismiss, modifier = Modifier.fillMaxWidth().padding(top = 8.dp)) {
                Text("取消", fontSize = 19.sp, fontWeight = FontWeight.Bold)
            }
        }
    }
}
