package dev.roxi.app

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.*
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.StrokeJoin
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.drawscope.scale
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

private val Day = lightColorScheme(
    primary = Color(0xff7034e8), onPrimary = Color.White,
    primaryContainer = Color(0xffe9d9ff), onPrimaryContainer = Color(0xff350970),
    secondary = Color(0xff156d9a), secondaryContainer = Color(0xffe0edff),
    onSecondaryContainer = Color(0xff244f91),
    surface = Color.White, onSurface = Color(0xff201e25),
    surfaceVariant = Color(0xffefeaf8), onSurfaceVariant = Color(0xff615b71),
    background = Color(0xfff8f5ff), onBackground = Color(0xff200943),
    outline = Color(0xff8d89a9), outlineVariant = Color(0xffd9d1eb),
    surfaceContainerHigh = Color.White, inverseSurface = Color(0xff2b264c),
    inverseOnSurface = Color.White, inversePrimary = Color(0xffcdc4ff)
)

private val Night = darkColorScheme(
    primary = Color(0xffbcb0ff), onPrimary = Color(0xff23165e),
    primaryContainer = Color(0xff3c345e), onPrimaryContainer = Color(0xffe6deff),
    secondary = Color(0xff96c4ff), secondaryContainer = Color(0xff243c62),
    onSecondaryContainer = Color(0xffdcecff),
    surface = Color(0xff22213b), onSurface = Color(0xfff6f4ff),
    surfaceVariant = Color(0xff302f4d), onSurfaceVariant = Color(0xffbdbada),
    background = Color(0xff151429), onBackground = Color(0xfff6f4ff),
    outline = Color(0xff9892b8), outlineVariant = Color(0xff3b395c),
    surfaceContainerHigh = Color(0xff282740), inverseSurface = Color(0xffeeeaff),
    inverseOnSurface = Color(0xff241d40), inversePrimary = Color(0xff513ec5)
)

internal val palette: ColorScheme @Composable get() = MaterialTheme.colorScheme
internal val panelShape = RoundedCornerShape(20.dp)
internal val fieldShape = RoundedCornerShape(17.dp)

@Composable
internal fun RoxiTheme(content: @Composable () -> Unit) {
    MaterialTheme(colorScheme = if (isSystemInDarkTheme()) Night else Day, content = content)
}

@Composable
internal fun Modifier.panel() = this.fillMaxWidth()
    .clip(panelShape).background(palette.surface)
    .border(1.dp, palette.outlineVariant, panelShape)

@Composable
internal fun RowScope.Title(text: String) {
    Text(text, Modifier.weight(1f), fontSize = 24.sp, color = ink, fontWeight = FontWeight.Bold,
        maxLines = 1, overflow = TextOverflow.Ellipsis)
}

@Composable
internal fun Hint(text: String, modifier: Modifier = Modifier) {
    Text(text, modifier, fontSize = 14.sp, lineHeight = 20.sp, color = palette.onSurfaceVariant,
        overflow = TextOverflow.Ellipsis, maxLines = 4)
}

@Composable
internal fun ChoiceBar(
    options: List<String>, selected: Int, modifier: Modifier = Modifier,
    enabled: Boolean = true, strong: Boolean = false, onChoice: (Int) -> Unit
) {
    val fill = if (strong) palette.primary else palette.primaryContainer
    val selectedText = if (strong) palette.onPrimary else palette.onPrimaryContainer
    Row(modifier.fillMaxWidth().clip(fieldShape).background(palette.surface)
        .border(1.dp, palette.outlineVariant, fieldShape).selectableGroup().padding(3.dp)) {
        options.forEachIndexed { index, title ->
            val active = selected == index
            Box(
                Modifier.weight(1f).heightIn(min = 48.dp).clip(RoundedCornerShape(12.dp))
                    .background(if (active) fill else Color.Transparent)
                    .selectable(active, enabled, Role.RadioButton) { if (!active) onChoice(index) }
                    .padding(horizontal = 2.dp, vertical = 6.dp),
                contentAlignment = Alignment.Center
            ) {
                Text(title, fontSize = if (options.size <= 3) 17.sp else 14.sp, lineHeight = 22.sp,
                    color = if (active) selectedText else palette.onSurfaceVariant,
                    fontWeight = if (active) FontWeight.Bold else FontWeight.Normal,
                    maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
        }
    }
}

internal enum class Mark {
    Sliders, Back, Next, Down, Up, Add, Check, Cross, Search, Trash, Minus,
    Server, Update, File, Link, Eye, Hidden, Branch, Expand, Scan, Edit,
    Gear, Shield, Help, Alert, Info, Apps, Globe, Pie, Layers, More, Filter, Pulse, Copy, Forward,
    Proxy, Clipboard, Book, Package
}

@Composable
internal fun Tool(
    mark: Mark, label: String, enabled: Boolean = true, tint: Color = ink,
    onClick: () -> Unit
) {
    IconButton(onClick, enabled = enabled, modifier = Modifier.size(48.dp)
        .semantics { contentDescription = label }) {
        Glyph(mark, if (enabled) tint else palette.outline, when (mark) {
            Mark.Gear -> 32.dp
            Mark.Back, Mark.Add -> 27.dp
            else -> 22.dp
        })
    }
}

// The same round stroke and optical size are used on all Android screens.
@Composable
internal fun Glyph(mark: Mark, color: Color = LocalContentColor.current, side: Dp = 22.dp) {
    Canvas(Modifier.size(side)) {
        val line = Stroke(1.85f, cap = StrokeCap.Round, join = StrokeJoin.Round)
        scale(size.minDimension / 24, Offset.Zero) {
            fun path(vararg p: Int) {
                val shape = Path()
                shape.moveTo(p[0].toFloat(), p[1].toFloat())
                for (i in 2 until p.size step 2) shape.lineTo(p[i].toFloat(), p[i + 1].toFloat())
                drawPath(shape, color, style = line)
            }
            fun ring(x: Int, y: Int, r: Float = 2.2f) {
                drawCircle(color, r, Offset(x.toFloat(), y.toFloat()), style = line)
            }
            fun arc(start: Float, sweep: Float, center: Offset, radius: Float) {
                drawArc(color, start, sweep, false, center - Offset(radius, radius),
                    Size(2 * radius, 2 * radius), style = line)
            }
            when (mark) {
                Mark.Sliders -> {
                    path(3,7, 6,7); ring(9,7); path(12,7, 21,7)
                    path(3,17, 12,17); ring(15,17); path(18,17, 21,17)
                }
                Mark.Back -> { path(11,4, 3,12, 11,20); path(3,12, 21,12) }
                Mark.Next -> path(9,6, 15,12, 9,18)
                Mark.Expand -> path(6,9, 12,15, 18,9)
                Mark.Scan -> {
                    path(4,9, 4,4, 9,4); path(15,4, 20,4, 20,9)
                    path(4,15, 4,20, 9,20); path(15,20, 20,20, 20,15)
                }
                Mark.Edit -> {
                    path(4,16, 16,4, 20,8, 8,20, 4,20, 4,16)
                    path(13,7, 17,11)
                }
                Mark.Down -> { path(12,3, 12,21); path(5,14, 12,21, 19,14) }
                Mark.Up -> { path(12,21, 12,3); path(5,10, 12,3, 19,10) }
                Mark.Add -> { path(4,12, 20,12); path(12,4, 12,20) }
                Mark.Check -> path(4,12, 9,17, 20,6)
                Mark.Minus -> { ring(12,12,9.5f); path(8,12, 16,12) }
                Mark.Cross -> { path(6,6, 18,18); path(18,6, 6,18) }
                Mark.Search -> { ring(10,10,6.5f); path(15,15, 21,21) }
                Mark.Trash -> {
                    path(3,6, 21,6); path(6,6, 7,21, 17,21, 18,6)
                    path(9,6, 9,3, 15,3, 15,6); path(10,10, 10,16); path(14,10, 14,16)
                }
                Mark.Server -> {
                    for (y in listOf(4,14)) {
                        drawRoundRect(color, Offset(3f,y.toFloat()), Size(18f,6f),
                            CornerRadius(2f), style = line)
                        path(6,y+3, 6,y+3); path(9,y+3, 9,y+3)
                    }
                }
                Mark.Update -> {
                    arc(-178f, 150f, Offset(12f,12f), 8f); path(15,9, 20,9, 20,4)
                    arc(2f, 150f, Offset(12f,12f), 8f); path(9,15, 4,15, 4,20)
                }
                Mark.File -> {
                    path(5,3, 14,3, 19,8, 19,21, 5,21, 5,3)
                    path(14,3, 14,8, 19,8); path(9,13, 15,13); path(9,17, 13,17)
                }
                Mark.Link -> {
                    arc(45f, 180f, Offset(8f,16f), 4.24f)
                    arc(225f, 180f, Offset(16f,8f), 4.24f)
                    path(5,13, 8,10); path(11,19, 14,16)
                    path(13,5, 10,8); path(19,11, 16,14); path(9,15, 15,9)
                }
                Mark.Eye, Mark.Hidden -> {
                    val eye = Path().apply {
                        moveTo(2f,12f)
                        cubicTo(7f,2f, 17f,2f, 22f,12f)
                        cubicTo(17f,22f, 7f,22f, 2f,12f)
                    }
                    drawPath(eye, color, style = line)
                    ring(12,12,3f)
                    if (mark == Mark.Hidden) path(4,4, 20,20)
                }
                Mark.Branch -> {
                    ring(12,5,2.8f); ring(5,18,2.8f); ring(19,18,2.8f)
                    path(10,8, 6,15); path(14,8, 18,15)
                }
                Mark.Gear -> {
                    ring(12,12,3.5f)
                    path(10,2, 14,2, 15,5, 18,6, 20,6, 22,10, 20,12, 22,15, 20,19,
                        17,18, 15,19, 14,22, 10,22, 9,19, 7,18, 4,19, 2,15, 4,12,
                        2,10, 4,6, 7,6, 9,5, 10,2)
                }
                Mark.Shield -> {
                    val p = Path().apply {
                        moveTo(12f,2f); lineTo(21f,6f); lineTo(21f,12f)
                        cubicTo(21f,17f,17f,20f,12f,22f)
                        cubicTo(7f,20f,3f,17f,3f,12f); lineTo(3f,6f); close()
                    }
                    drawPath(p, color, style = line)
                }
                Mark.Help -> {
                    arc(0f,180f,Offset(9f,9f),6f)
                    path(3,9, 3,4, 5,4); path(15,9, 15,4, 13,4)
                    path(9,15, 9,17)
                    arc(0f,180f,Offset(14.5f,16.5f),5.5f)
                    path(20,16, 20,12); ring(20,10,2.3f)
                }
                Mark.Alert -> { path(12,3, 22,21, 2,21, 12,3); path(12,10, 12,14); path(12,17, 12,17) }
                Mark.Info -> { ring(12,12,9.5f); path(12,11, 12,17); path(12,7, 12,7) }
                Mark.Apps -> for (x in listOf(3f,14f)) for (y in listOf(3f,14f)) {
                    drawRoundRect(color, Offset(x,y),Size(7f,7f), CornerRadius(1.6f),style=line)
                }
                Mark.Globe -> {
                    ring(12,12,9.5f); path(3,12, 21,12)
                    drawOval(color,Offset(8f,2.5f),Size(8f,19f),style=line)
                }
                Mark.Pie -> {
                    arc(0f,270f,Offset(11f,13f),9f); path(11,4, 11,13, 20,13)
                    arc(-90f,90f,Offset(15f,9f),7f); path(15,2, 15,9, 22,9)
                }
                Mark.Layers -> {
                    path(2,7, 12,2, 22,7, 12,12, 2,7)
                    path(2,12, 12,17, 22,12); path(2,17, 12,22, 22,17)
                }
                Mark.More -> for(x in listOf(5f,12f,19f)) drawCircle(color,1.6f,Offset(x,12f))
                Mark.Filter -> path(2,4, 22,4, 14,13, 14,21, 10,19, 10,13, 2,4)
                Mark.Pulse -> path(2,12, 6,12, 9,3, 15,21, 18,12, 22,12)
                Mark.Copy -> {
                    drawRoundRect(color, Offset(3f,7f),Size(14f,14f),CornerRadius(2f),style=line)
                    path(7,7, 7,3, 21,3, 21,17, 17,17)
                }
                Mark.Forward -> { path(3,12, 21,12); path(14,5, 21,12, 14,19) }
                Mark.Proxy -> { path(3,19, 3,15, 8,10, 21,10); path(15,4, 21,10, 15,16) }
                Mark.Clipboard -> {
                    path(8,5, 4,5, 4,22, 20,22, 20,5, 16,5)
                    drawRoundRect(color,Offset(8f,2f),Size(8f,5f),CornerRadius(2f),style=line)
                }
                Mark.Book -> path(2,4, 7,3, 12,5, 17,3, 22,4, 22,20, 17,19, 12,21, 7,19, 2,20, 2,4, 7,3, 12,5, 12,21)
                Mark.Package -> { path(12,2, 21,7, 21,17, 12,22, 3,17, 3,7, 12,2); path(3,7, 12,12, 21,7); path(12,12, 12,22) }
            }
        }
    }
}
