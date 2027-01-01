package dev.roxi.app

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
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
    var selecting by remember(revision) { mutableStateOf<Node?>(null) }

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
    selecting?.let { node ->
        AlertDialog(onDismissRequest = { selecting = null },
            title = { Text("切换服务器？") },
            text = { Text("将切换到「${node.confirmationLabel}」，原服务器保留为备用。现有连接可能短暂中断。") },
            confirmButton = {
                TextButton(onClick = {
                    selecting = null
                    send(Cmd.SelectServer(node, revision))
                }, enabled = enabled) { Text("切换") }
            },
            dismissButton = { TextButton(onClick = { selecting = null }) { Text("取消") } })
    }

    LazyColumn(Modifier.fillMaxSize(), contentPadding = PaddingValues(16.dp, 10.dp),
        verticalArrangement = Arrangement.spacedBy(10.dp)) {
        item {
            if (full) Hint("已保存 $MAX_SERVERS 台服务器，删除后可继续添加")
            else ImportButtons(Modifier, send, enabled)
        }
        state.node?.let { current ->
            item {
                Text("当前服务器", Modifier.padding(start = 4.dp, top = 6.dp), fontWeight = FontWeight.SemiBold)
            }
            item { ServerRow(current, enabled, { edit(current) }, { deleting = current }) }
            item {
                Column(Modifier.panel().padding(16.dp)) {
                    val detail = when {
                        state.backups.isEmpty() -> "添加备用服务器后可开启。"
                        !state.probes -> "主动探测已关闭，自动切换暂停。"
                        state.mode == Mode.DIRECT -> "全部直连模式下暂停自动切换。"
                        else -> "当前连接与新建握手连续两次都失败时，按列表顺序验证备用服务器并切换到首台可用的服务器。不会自动切回。"
                    }
                    Preference("自动切换服务器", detail, state.autoSwitch, enabled && state.backups.isNotEmpty()) {
                        send(Cmd.AutoSwitch(it, revision))
                    }
                }
            }
            item {
                Text("备用服务器（${state.backups.size}）", Modifier.padding(start = 4.dp, top = 6.dp),
                    fontWeight = FontWeight.SemiBold)
            }
        }
        if (state.backups.isEmpty()) item {
            OutlinedButton(onClick = { edit(null) }, enabled = enabled, shape = fieldShape,
                modifier = Modifier.fillMaxWidth().heightIn(min = 50.dp)) {
                Glyph(Mark.Add, side = 18.dp)
                Text(if (state.node == null) "添加服务器" else "添加备用服务器")
            }
        }
        items(state.backups) { node ->
            ServerRow(node, enabled, { edit(node) }, { deleting = node }) {
                if (state.status == Status.RUNNING) selecting = node
                else send(Cmd.SelectServer(node, revision))
            }
        }
    }
}

@Composable
private fun ServerRow(node: Node, enabled: Boolean, edit: () -> Unit, delete: () -> Unit,
                      select: (() -> Unit)? = null) {
    Row(Modifier.panel().clickable(enabled = enabled, onClick = edit)
        .padding(start = 16.dp, end = 4.dp, top = 10.dp, bottom = 10.dp),
        verticalAlignment = Alignment.CenterVertically) {
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Text(node.name.ifBlank { node.host }, fontSize = 16.sp, fontWeight = FontWeight.SemiBold,
                maxLines = 1, overflow = TextOverflow.Ellipsis)
            Hint(node.endpoint)
        }
        if (select != null) TextButton(onClick = select, enabled = enabled) { Text("切换") }
        Tool(Mark.Edit, "编辑服务器", enabled, onClick = edit)
        Tool(Mark.Trash, "删除服务器", enabled, palette.onSurfaceVariant, delete)
    }
}
