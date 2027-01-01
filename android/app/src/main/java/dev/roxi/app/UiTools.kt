package dev.roxi.app

import android.content.ClipData
import android.content.ClipboardManager
import android.os.SystemClock
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.repeatOnLifecycle
import kotlinx.coroutines.delay

@Composable
private fun Note(text: String) {
    Text(text, color = palette.onSurfaceVariant, fontSize = 13.sp, lineHeight = 20.sp)
}

@Composable
internal fun Preference(title: String, detail: String, checked: Boolean, enabled: Boolean, change: (Boolean) -> Unit) {
    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp)) {
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(4.dp)) {
            Text(title, fontWeight = FontWeight.SemiBold)
            Note(detail)
        }
        Switch(checked, change, enabled = enabled)
    }
}

@Composable
internal fun DiagnosticsPage(state: UiState, send: (Cmd) -> Unit) {
    val context = LocalContext.current
    val test = state.diagnosis
    var now by remember { mutableLongStateOf(SystemClock.elapsedRealtime()) }
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    LaunchedEffect(lifecycle) {
        lifecycle.repeatOnLifecycle(Lifecycle.State.STARTED) {
            while (true) {
                now = SystemClock.elapsedRealtime()
                delay(1000)
            }
        }
    }
    LazyColumn(Modifier.fillMaxSize(), contentPadding = PaddingValues(16.dp, 10.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp)) {
        item {
            Column(Modifier.panel().padding(16.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                Preference("主动探测", "关闭后暂停自动检查节点、测速和自适应分流，仍可手动诊断。",
                    state.probes, !state.switching) { send(Cmd.Probes(it)) }
                HorizontalDivider(color = palette.outlineVariant)
                Preference("自动恢复 VPN", "系统回收进程、重启或升级后，尝试恢复先前开启的 VPN。手动停止或撤销授权后不恢复。",
                    state.recover, !state.switching) { send(Cmd.Recover(it)) }
            }
        }
        item {
            Column(Modifier.panel().padding(16.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Text("连接诊断", Modifier.weight(1f), fontWeight = FontWeight.Bold)
                    TextButton(onClick = { send(Cmd.Test) },
                        enabled = !state.testing && !state.switching && state.node != null) {
                        Text(if (state.testing) "检测中" else "手动诊断")
                    }
                }
                listOf("当前网络" to test.network, "节点 ICMP" to test.ping,
                    "HY2 当前连接" to test.session, "HY2 新建握手" to test.handshake,
                    "代理 DNS" to test.dns, "Google 出口" to test.primary, "Cloudflare 备用站" to test.backup
                ).forEach { (name, result) ->
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Text(name, Modifier.weight(1f), fontSize = 14.sp)
                        Text(result, fontSize = 14.sp, color = if (result.endsWith("失败")) palette.error else palette.primary)
                    }
                }
                Note("当前连接失效且新建握手成功时，Roxi 会自动重连。手动诊断还会检查出口，主站失败时再试备用站。仅在开启 VPN 且非全部直连时检查代理 DNS。")
            }
        }
        item {
            Column(Modifier.padding(horizontal = 4.dp)) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Text("诊断时间线", Modifier.weight(1f), fontWeight = FontWeight.Bold)
                    TextButton(enabled = state.events.isNotEmpty(), onClick = {
                        val text = state.timelineReport(now)
                        context.getSystemService(ClipboardManager::class.java)
                            .setPrimaryClip(ClipData.newPlainText("Roxi", text))
                    }) { Text("复制") }
                    Tool(Mark.Trash, "清空时间线", state.events.isNotEmpty()) { send(Cmd.ClearEvents) }
                }
                Note("当前规则 ${ruleVersion(state.version)}。仅在内存中保留最近 60 条事件，复制时仅含规则版本、相对时间与事件类型。")
            }
        }
        items(state.events) {
            Row(Modifier.padding(horizontal = 4.dp), horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                Hint(it.age(now))
                Text(it.event.label, fontSize = 14.sp)
            }
        }
    }
}

@Composable
internal fun PreviewPage(state: UiState, send: (Cmd) -> Unit) {
    var input by remember { mutableStateOf("") }
    val focus = LocalFocusManager.current
    val ready = state.status == Status.RUNNING && state.mode == Mode.RULE
    val result = state.preview?.takeIf { ready && it.input == input }
    LazyColumn(Modifier.fillMaxSize(), contentPadding = PaddingValues(16.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp)) {
        item {
            OutlinedTextField(input, { input = it.take(300) }, modifier = Modifier.fillMaxWidth(),
                singleLine = true, shape = fieldShape, label = { Text("域名") },
                placeholder = { Text("services.googleapis.cn") },
                keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Uri, autoCorrectEnabled = false))
        }
        item {
            Note("仅在本机匹配当前域名规则，不查询 DNS 或访问目标。实际连接还可能受应用、IP 和自适应分流影响。")
        }
        item {
            Button(onClick = { focus.clearFocus(); send(Cmd.PreviewDomain(input)) },
                enabled = ready && input.isNotBlank(), shape = fieldShape,
                modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp)) {
                Text(if (ready) "预演分流" else "请先开启按规则模式的 VPN")
            }
        }
        if (result != null) {
            item {
                Text(if (result.proxy) "预计走代理" else "预计直连", fontWeight = FontWeight.Bold, fontSize = 18.sp)
                Note("当前规则 "+ruleVersion(state.version)+"。"+if (result.adaptive) "命中默认出口，符合自适应分流条件。" else "按优先级排列，第一条生效。")
            }
            itemsIndexed(result.candidates) { i, label ->
                Text("${i+1}  $label", Modifier.panel().padding(16.dp),
                    color = if (i == 0) palette.primary else palette.onSurfaceVariant)
            }
        }
    }
}
