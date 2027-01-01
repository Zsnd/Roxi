package dev.roxi.app

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import java.util.Locale

private val units = arrayOf("B", "KB", "MB", "GB", "TB", "PB", "EB")

internal fun amount(bytes: Long): String {
    var n = bytes.coerceAtLeast(0).toDouble()
    var i = 0
    while (n >= 1024 && i < units.lastIndex) { n /= 1024; i++ }
    val digits = when {
        i == 0 || n >= 100 -> "%.0f"
        n >= 10 -> "%.1f"
        else -> "%.2f"
    }
    return String.format(Locale.US, digits, n) + " " + units[i]
}

private val Bytes.sum: Long get() = up + down
private val Totals.sum: Long get() = proxy.sum + direct.sum + other.sum

@Composable
internal fun HomePage(state: UiState, send: (Cmd) -> Unit, configure: () -> Unit, traffic: () -> Unit) {
    BoxWithConstraints(Modifier.fillMaxSize()) {
        val compact = maxWidth < 355.dp || maxHeight < 565.dp
        val button = if (compact) 126.dp else 152.dp
        val top = if (maxHeight >= 620.dp) 32.dp else 16.dp
        val minimum = maxHeight
        Column(
            Modifier.fillMaxWidth().verticalScroll(rememberScrollState()).heightIn(min = minimum)
                .padding(horizontal = 16.dp).padding(top = 2.dp, bottom = 16.dp),
            verticalArrangement = Arrangement.SpaceEvenly
        ) {
            Column(Modifier.fillMaxWidth().padding(top = top / 2, bottom = top),
                horizontalAlignment = Alignment.CenterHorizontally) {
                Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                    Speed(Modifier.weight(1f), true, state.speed.up)
                    Power(state.status, button, state.node != null) {
                        if (state.node == null && state.status == Status.STOPPED) configure()
                        else send(Cmd.Toggle)
                    }
                    Speed(Modifier.weight(1f), false, state.speed.down)
                }
                val label = when (state.status) {
                    Status.RUNNING -> state.health.label
                    Status.STARTING -> "正在连接"
                    Status.STOPPING -> "正在断开"
                    Status.STOPPED -> "未连接"
                }
                Text(label, fontSize = 21.sp, fontWeight = FontWeight.Bold,
                    modifier = Modifier.padding(top = 9.dp))
            }
            Column(Modifier.panel().padding(bottom = 12.dp)) {
                Row(Modifier.fillMaxWidth().clickable(enabled = !state.switching, onClick = configure)
                    .padding(horizontal = 16.dp, vertical = 15.dp),
                    horizontalArrangement = Arrangement.spacedBy(12.dp), verticalAlignment = Alignment.CenterVertically) {
                    TileIcon(Mark.Server)
                    Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                        val title = state.node?.run { name.ifBlank { host } } ?: "手动配置"
                        Text(title, fontSize = 16.sp, fontWeight = FontWeight.SemiBold,
                            maxLines = 1, overflow = TextOverflow.Ellipsis)
                        Hint(if (state.node == null) "Hysteria 2" else "Hysteria 2 · 管理服务器（${state.backups.size + 1}）")
                    }
                    Glyph(Mark.Next, palette.onSurfaceVariant, 18.dp)
                }
                if (state.node == null) {
                    ImportButtons(Modifier.padding(horizontal = 12.dp), send)
                    Spacer(Modifier.height(12.dp))
                } else {
                    HorizontalDivider(Modifier.padding(horizontal = 16.dp), color = palette.outlineVariant)
                    Row(Modifier.fillMaxWidth().padding(start = 18.dp, top = 5.dp, end = 6.dp, bottom = 8.dp),
                        verticalAlignment = Alignment.CenterVertically) {
                        Delay("节点延迟", state.latency, Modifier.weight(1f))
                        Delay("出口请求", state.exitDelay, Modifier.weight(1f))
                        if (state.testing) {
                            Box(Modifier.size(48.dp), contentAlignment = Alignment.Center) {
                                CircularProgressIndicator(Modifier.size(21.dp), strokeWidth = 2.dp)
                            }
                        } else Tool(Mark.Timer, "测延迟", !state.switching) { send(Cmd.Test) }
                    }
                }
                ChoiceBar(Mode.entries.map { it.title }, state.mode.ordinal,
                    Modifier.padding(horizontal = 12.dp), !state.switching) {
                    send(Cmd.ChangeMode(Mode.entries[it]))
                }
            }
            Column(Modifier.padding(top = 12.dp).panel().clickable(onClick = traffic).padding(17.dp)) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Text("本月流量", Modifier.weight(1f), fontSize = 16.sp, fontWeight = FontWeight.SemiBold)
                    Text(amount(state.month.sum), fontSize = 16.sp, fontWeight = FontWeight.Bold)
                    Spacer(Modifier.width(6.dp))
                    Glyph(Mark.Next, palette.onSurfaceVariant, 18.dp)
                }
                SplitBar(state.month)
                Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
                    Legend("代理", state.month.proxy.sum, palette.primary, Modifier.weight(1f))
                    Legend("直连", state.month.direct.sum, palette.secondary, Modifier.weight(1f))
                }
                if (state.month.other.sum > 0L) {
                    Legend("其他", state.month.other.sum, palette.onSurfaceVariant, Modifier.padding(top = 6.dp))
                }
            }
        }
    }
}

@Composable
private fun Power(status: Status, side: Dp, configured: Boolean, activate: () -> Unit) {
    val active = status == Status.RUNNING
    val pending = status == Status.STARTING || status == Status.STOPPING
    val primary = palette.primary
    val shadow = if (isSystemInDarkTheme()) Color(0xff8971ff) else Color(0xff846cfa)
    val face = Brush.linearGradient(
        if (active) listOf(Color(0xff887aff), Color(0xff5140d9)) else
            listOf(palette.surface, palette.surface, palette.primaryContainer)
    )
    val label = when {
        pending -> if (status == Status.STARTING) "正在连接" else "正在断开"
        active -> "停止"
        configured -> "启动"
        else -> "配置服务器"
    }
    Box(Modifier.size(side), contentAlignment = Alignment.Center) {
        Canvas(Modifier.fillMaxSize()) {
            val r = size.minDimension / 2f
            drawCircle(Brush.radialGradient(
                listOf(shadow.copy(alpha = .36f), shadow.copy(alpha = .19f), Color.Transparent),
                center, r), r)
            drawCircle(primary.copy(alpha = .12f), r * .98f, style = Stroke(1.dp.toPx()))
            drawCircle(primary.copy(alpha = if (active) .35f else .22f), r * .87f, style = Stroke(1.dp.toPx()))
            if (active) {
                drawArc(primary, -72f, 66f, false, Offset(r * .13f, r * .13f),
                    Size(1.74f * r, 1.74f * r), style = Stroke(2.dp.toPx(), cap = StrokeCap.Round))
            }
        }
        if (pending) CircularProgressIndicator(Modifier.size(side * .87f), strokeWidth = 3.dp)
        Box(
            Modifier.size(side * .76f).clip(CircleShape).background(face)
                .semantics { contentDescription = label }
                .clickable(enabled = !pending, role = Role.Button, onClick = activate),
            contentAlignment = Alignment.Center
        ) {
            Glyph(Mark.Power, if (active) Color.White else primary, side * .36f)
        }
    }
}

@Composable
private fun Speed(modifier: Modifier, up: Boolean, n: Long) {
    val reading = amount(n)
    Column(modifier, horizontalAlignment = Alignment.CenterHorizontally) {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(4.dp)) {
            Glyph(if (up) Mark.Up else Mark.Down, if (up) palette.primary else palette.secondary, 15.dp)
            Hint(if (up) "上传" else "下载")
        }
        Text(reading.substringBefore(' '), fontSize = 21.sp, fontWeight = FontWeight.Bold,
            modifier = Modifier.padding(top = 4.dp), maxLines = 1, overflow = TextOverflow.Ellipsis)
        Hint(reading.substringAfter(' ') + "/s")
    }
}

@Composable
private fun Delay(label: String, value: String, modifier: Modifier) {
    Column(modifier) {
        Hint(label)
        Text(value, fontWeight = FontWeight.Medium, fontSize = 14.sp, lineHeight = 19.sp,
            maxLines = 1, overflow = TextOverflow.Ellipsis)
    }
}

@Composable
private fun SplitBar(value: Totals) {
    val proxy = palette.primary
    val direct = palette.secondary
    val other = palette.onSurfaceVariant
    Canvas(Modifier.fillMaxWidth().padding(vertical = 14.dp).height(7.dp)
        .clip(CircleShape).background(palette.surfaceVariant)) {
        if (value.sum <= 0L) return@Canvas
        if (value.other.sum > 0L) drawRect(other)
        val proxyWidth = size.width * value.proxy.sum.toFloat() / value.sum
        val directWidth = size.width * value.direct.sum.toFloat() / value.sum
        drawRect(proxy, size = Size(proxyWidth, size.height))
        drawRect(direct, Offset(proxyWidth, 0f), Size(directWidth, size.height))
    }
}

@Composable
private fun Legend(label: String, bytes: Long, tint: Color, modifier: Modifier) {
    Row(modifier, verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(6.dp)) {
        Box(Modifier.size(8.dp).background(tint, CircleShape))
        Hint(label)
        Text(amount(bytes), fontSize = 14.sp, fontWeight = FontWeight.Medium, maxLines = 1,
            overflow = TextOverflow.Ellipsis)
    }
}

@Composable
internal fun TrafficPage(state: UiState) {
    var period by rememberSaveable { mutableIntStateOf(1) }
    val value = when (period) {
        0 -> state.session
        1 -> state.month
        else -> state.total
    }
    Column(Modifier.fillMaxWidth().verticalScroll(rememberScrollState()).padding(16.dp),
        verticalArrangement = Arrangement.spacedBy(14.dp)) {
        ChoiceBar(listOf("本次", "本月", "累计"), period) { period = it }
        Column(Modifier.panel().padding(18.dp)) {
            Hint("合计")
            Text(amount(value.sum), fontWeight = FontWeight.Bold, fontSize = 29.sp)
            SplitBar(value)
            for ((name, split, tint) in listOf(
                Triple("代理", value.proxy, palette.primary), Triple("直连", value.direct, palette.secondary),
                Triple("其他", value.other, palette.onSurfaceVariant)
            )) {
                if (name == "其他" && split.sum == 0L) continue
                Row(Modifier.fillMaxWidth().padding(vertical = 10.dp),
                    verticalAlignment = Alignment.CenterVertically) {
                    Box(Modifier.size(9.dp).background(tint, CircleShape))
                    Text(name, Modifier.weight(1f).padding(start = 8.dp), fontWeight = FontWeight.Medium)
                    Text(amount(split.sum), fontWeight = FontWeight.SemiBold)
                }
                Row(Modifier.fillMaxWidth().padding(bottom = 10.dp)) {
                    Hint("↑  " + amount(split.up), Modifier.weight(1f))
                    Hint("↓  " + amount(split.down), Modifier.weight(1f))
                }
            }
        }
    }
}
