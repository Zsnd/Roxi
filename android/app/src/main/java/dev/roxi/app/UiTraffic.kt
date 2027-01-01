package dev.roxi.app

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Text
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.rotate
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontWeight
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
    val number = String.format(Locale.US, digits, n)
    return (if ('.' in number) number.trimEnd('0').trimEnd('.') else number) + " " + units[i]
}

private val Bytes.sum: Long get() = up + down
internal val Totals.sum: Long get() = proxy.sum + direct.sum + other.sum

@Composable
internal fun TrafficPage(state: UiState) {
    var period by rememberSaveable { mutableIntStateOf(1) }
    var expanded by rememberSaveable(period) { mutableIntStateOf(-1) }
    val value = when (period) {
        0 -> state.session
        1 -> state.month
        else -> state.total
    }
    val rows = listOfNotNull(
        Triple("代理", value.proxy, palette.primary), Triple("直连", value.direct, palette.secondary),
        if (value.other.sum > 0L) Triple("其他", value.other, palette.outline) else null
    )
    Column(Modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(16.dp),
        verticalArrangement = Arrangement.spacedBy(20.dp)) {
        ChoiceBar(listOf("本次", "本月", "累计"), period, strong = true) { period = it }
        Column(Modifier.panel().padding(20.dp, 19.dp)) {
            Text(listOf("本次流量", "本月流量", "累计流量")[period], fontSize = 17.sp, color = palette.onSurfaceVariant)
            val total = amount(value.sum)
            Row(Modifier.padding(top = 10.dp), verticalAlignment = Alignment.CenterVertically) {
                Text(total.substringBefore(" "), Modifier.alignByBaseline(), fontWeight = FontWeight.Black,
                    fontSize = 48.sp, lineHeight = 56.sp, color = ink)
                Text(total.substringAfter(" "), Modifier.padding(start = 7.dp).alignByBaseline(),
                    fontWeight = FontWeight.Bold, fontSize = 28.sp, color = ink)
            }
            Row(Modifier.padding(vertical = 18.dp).fillMaxWidth().height(18.dp)
                .clip(CircleShape).background(palette.surfaceVariant)) {
                for ((_, bytes, color) in rows) if (bytes.sum > 0) {
                    Spacer(Modifier.fillMaxHeight().weight(bytes.sum.toFloat() / value.sum).background(color))
                }
            }
            rows.forEachIndexed { index, (name, bytes, color) ->
                if (index > 0) PanelLine()
                val open = expanded == index
                Row(Modifier.fillMaxWidth().clickable(role = Role.Button,
                    onClickLabel = if (open) "收起上下行流量" else "查看上下行流量") {
                    expanded = if (open) -1 else index
                }.heightIn(min = 54.dp), verticalAlignment = Alignment.CenterVertically) {
                    Spacer(Modifier.size(16.dp).background(color, CircleShape))
                    Text(name, Modifier.weight(1f).padding(horizontal = 12.dp), fontSize = 18.sp,
                        fontWeight = FontWeight.SemiBold)
                    Text(amount(bytes.sum), fontSize = 17.sp)
                    Box(Modifier.padding(start = 6.dp).rotate(if (open) 180f else 0f)) {
                        Glyph(Mark.Expand, palette.onSurfaceVariant, 18.dp)
                    }
                }
                if (open) {
                    Row(Modifier.fillMaxWidth().padding(start = 28.dp, bottom = 12.dp)) {
                        Hint("上传 ${amount(bytes.up)}", Modifier.weight(1f))
                        Hint("下载 ${amount(bytes.down)}", Modifier.weight(1f))
                    }
                }
            }
        }
        Column(Modifier.panel()) {
            TrafficDirection(Mark.Up, "上传", rows.sumOf { it.second.up })
            PanelLine()
            TrafficDirection(Mark.Down, "下载", rows.sumOf { it.second.down })
        }
        if (period == 0 && state.status == Status.RUNNING) {
            Hint("当前速度  ↑ ${amount(state.speed.up)}/s    ↓ ${amount(state.speed.down)}/s", Modifier.padding(start = 8.dp))
        }
        if (period == 1) Hint("每月 1 日重新统计", Modifier.padding(start = 8.dp))
    }
}

@Composable
private fun TrafficDirection(mark: Mark, title: String, total: Long) {
    Row(Modifier.fillMaxWidth().heightIn(min = 66.dp).padding(18.dp, 12.dp),
        verticalAlignment = Alignment.CenterVertically) {
        Glyph(mark, ink, 26.dp)
        Text(title, Modifier.weight(1f).padding(horizontal = 14.dp), fontSize = 18.sp, fontWeight = FontWeight.SemiBold)
        Text(amount(total), fontSize = 17.sp)
    }
}
