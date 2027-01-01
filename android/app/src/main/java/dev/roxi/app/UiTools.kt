package dev.roxi.app

import android.content.ClipData
import android.content.ClipboardManager
import android.os.SystemClock
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.repeatOnLifecycle
import kotlinx.coroutines.delay

@Composable
internal fun TroubleshootPage(state: UiState, check: () -> Unit, flows: () -> Unit, events: () -> Unit) {
    Column(Modifier.fillMaxWidth().padding(16.dp), verticalArrangement = Arrangement.spacedBy(14.dp)) {
        Text("哪里出了问题？", Modifier.padding(start = 4.dp), fontSize = 28.sp, lineHeight = 36.sp,
            color = ink, fontWeight = FontWeight.ExtraBold)
        Column(Modifier.panel()) {
            ProblemRow(Mark.Globe, "都连不上", "检查网络、服务器和代理出口", check)
            PanelLine()
            ProblemRow(Mark.Apps, "只有部分应用或网站异常", "查找连接，查看实际出口", flows)
        }
        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
            SectionHeading("最近异常", Modifier.weight(1f))
            TextButton(onClick = events) {
                Text("查看全部", fontSize = 16.sp, fontWeight = FontWeight.SemiBold)
                Glyph(Mark.Next, palette.primary, 18.dp)
            }
        }
        val recent = state.events.filter { it.event.kind() != EventKind.Other }.take(2)
        Column(Modifier.panel().clickable(role = Role.Button, onClick = events)) {
            if (recent.isEmpty()) Empty("暂无异常记录") else Timeline(recent, compact = true)
        }
    }
}

@Composable
private fun ProblemRow(mark: Mark, title: String, subtitle: String, action: () -> Unit) {
    Row(Modifier.fillMaxWidth().clickable(role = Role.Button, onClick = action)
        .heightIn(min = 80.dp).padding(16.dp, 12.dp),
        horizontalArrangement = Arrangement.spacedBy(12.dp), verticalAlignment = Alignment.CenterVertically) {
        Glyph(mark, ink, 32.dp)
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(4.dp)) {
            Text(title, fontWeight = FontWeight.Bold, fontSize = 18.sp, lineHeight = 24.sp)
            Text(subtitle, fontSize = 14.sp, lineHeight = 20.sp, color = palette.onSurfaceVariant)
        }
        Glyph(Mark.Next, ink, 20.dp)
    }
}

private enum class EventKind { Failure, Recovery, Network, Other }

private fun Event.kind() = when (this) {
    Event.RESTORE_FAILED, Event.DNS_FAILED, Event.RULE_FAILED, Event.BACKUPS_FAILED,
    Event.SWITCH_FAILED, Event.FRESH_FAILED, Event.CHECK_FAILED, Event.HANDSHAKE_FAILED,
    Event.EXIT_FAILED, Event.DNS_TEST_FAILED, Event.FLOW_FAILED, Event.IPV6_TIMEOUT -> EventKind.Failure
    Event.SERVER_FAILOVER, Event.RECONNECTED, Event.RECOVERED, Event.FRESH_RECOVERED, Event.BACKUP -> EventKind.Recovery
    Event.NETWORK, Event.TRY_BACKUPS -> EventKind.Network
    else -> EventKind.Other
}

@Composable
private fun Timeline(items: List<TimelineItem>, compact: Boolean = false) {
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    var now by remember { mutableLongStateOf(SystemClock.elapsedRealtime()) }
    LaunchedEffect(lifecycle) {
        lifecycle.repeatOnLifecycle(Lifecycle.State.STARTED) {
            while (true) {
                now = SystemClock.elapsedRealtime()
                delay(1000)
            }
        }
    }
    items.forEachIndexed { index, item ->
        val kind = item.event.kind()
        val (mark, tint) = when (kind) {
            EventKind.Failure -> Mark.Alert to warningInk
            EventKind.Recovery -> Mark.Check to goodInk
            EventKind.Network -> Mark.Globe to palette.primary
            EventKind.Other -> Mark.Info to palette.primary
        }
        Row(Modifier.fillMaxWidth().height(IntrinsicSize.Min).padding(horizontal = 16.dp),
            verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
            Column(Modifier.fillMaxHeight(), horizontalAlignment = Alignment.CenterHorizontally) {
                val line = Modifier.width(2.dp).weight(1f)
                Spacer(if (!compact && index > 0) line.background(palette.outlineVariant) else line)
                Box(Modifier.size(28.dp).background(tint.copy(alpha = 0.12f), CircleShape), Alignment.Center) {
                    Glyph(mark, tint, 21.dp)
                }
                Spacer(if (!compact && index < items.lastIndex) line.background(palette.outlineVariant) else line)
            }
            Column(Modifier.weight(1f)) {
                Column(Modifier.fillMaxWidth().heightIn(min = if (compact) 64.dp else 78.dp)
                    .padding(vertical = 10.dp), verticalArrangement = Arrangement.spacedBy(3.dp, Alignment.CenterVertically)) {
                    Hint(item.age(now))
                    Text(item.event.label, fontWeight = FontWeight.SemiBold, fontSize = if (compact) 16.sp else 18.sp,
                        lineHeight = if (compact) 22.sp else 24.sp)
                }
                if (index < items.lastIndex) HorizontalDivider(color = palette.outlineVariant)
            }
        }
    }
}

@Composable
internal fun EventsPage(state: UiState, send: (Cmd) -> Unit) {
    val context = LocalContext.current
    var confirming by remember { mutableStateOf(false) }
    if (confirming) {
        AlertDialog(onDismissRequest = { confirming = false }, title = { Text("清空最近事件？") },
            text = { Text("此操作会清空诊断时间线，保留连接记录和流量统计。") },
            confirmButton = {
                TextButton(onClick = { confirming = false; send(Cmd.ClearEvents) }) {
                    Text("清空", color = palette.error)
                }
            },
            dismissButton = { TextButton(onClick = { confirming = false }) { Text("取消") } })
    }
    LazyColumn(Modifier.fillMaxSize(), contentPadding = PaddingValues(16.dp, 12.dp),
        verticalArrangement = Arrangement.spacedBy(14.dp)) {
        item { SectionHeading("诊断时间线") }
        item {
            Column(Modifier.panel()) {
                if (state.events.isEmpty()) Empty("暂无事件记录") else Timeline(state.events)
            }
        }
        item {
            Text("仅在内存中保留最近 60 条事件", Modifier.fillMaxWidth(), textAlign = TextAlign.Center,
                fontSize = 14.sp, color = palette.onSurfaceVariant)
        }
        item {
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceEvenly) {
                TextButton(enabled = state.events.isNotEmpty(), onClick = {
                    val text = state.timelineReport(SystemClock.elapsedRealtime())
                    context.getSystemService(ClipboardManager::class.java)
                        .setPrimaryClip(ClipData.newPlainText("Roxi", text))
                }) {
                    Glyph(Mark.Copy)
                    Spacer(Modifier.width(8.dp))
                    Text("复制记录", fontWeight = FontWeight.Bold, fontSize = 16.sp)
                }
                TextButton(enabled = state.events.isNotEmpty(), onClick = { confirming = true },
                    colors = ButtonDefaults.textButtonColors(contentColor = palette.onSurfaceVariant)) {
                    Glyph(Mark.Trash)
                    Spacer(Modifier.width(8.dp))
                    Text("清空记录", fontWeight = FontWeight.Bold, fontSize = 16.sp)
                }
            }
        }
        item {
            Text("当前规则 ${ruleVersion(state.version)}。仅复制规则版本、相对时间和事件类型。",
                color = palette.onSurfaceVariant, fontSize = 14.sp, lineHeight = 20.sp)
        }
    }
}
