package dev.roxi.app

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.shape.CircleShape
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
    primary = Color(0xff5c4bd8), onPrimary = Color.White,
    primaryContainer = Color(0xffebe8ff), onPrimaryContainer = Color(0xff4936b4),
    secondary = Color(0xff156d9a), secondaryContainer = Color(0xffe0edff),
    onSecondaryContainer = Color(0xff244f91),
    surface = Color.White, onSurface = Color(0xff242143),
    surfaceVariant = Color(0xfff0effa), onSurfaceVariant = Color(0xff645f80),
    background = Color(0xfff6f5fe), onBackground = Color(0xff242143),
    outline = Color(0xff8d89a9), outlineVariant = Color(0xffe4e1f4),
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
internal val panelShape = RoundedCornerShape(22.dp)
internal val fieldShape = RoundedCornerShape(15.dp)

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
    Text(text, Modifier.weight(1f), fontSize = 19.sp, fontWeight = FontWeight.Bold,
        maxLines = 1, overflow = TextOverflow.Ellipsis)
}

@Composable
internal fun Hint(text: String, modifier: Modifier = Modifier) {
    Text(text, modifier, fontSize = 13.sp, lineHeight = 19.sp, color = palette.onSurfaceVariant,
        overflow = TextOverflow.Ellipsis, maxLines = 1)
}

@Composable
internal fun ChoiceBar(
    options: List<String>, selected: Int, modifier: Modifier = Modifier,
    enabled: Boolean = true, onChoice: (Int) -> Unit
) {
    Row(modifier.fillMaxWidth().clip(fieldShape).background(palette.surfaceVariant)
        .selectableGroup().padding(3.dp)) {
        options.forEachIndexed { index, title ->
            val active = selected == index
            Box(
                Modifier.weight(1f).heightIn(min = 44.dp).clip(RoundedCornerShape(12.dp))
                    .background(if (active) palette.surface else Color.Transparent)
                    .selectable(active, enabled, Role.RadioButton) { if (!active) onChoice(index) }
                    .padding(horizontal = 2.dp, vertical = 6.dp),
                contentAlignment = Alignment.Center
            ) {
                Text(title, fontSize = 14.sp, lineHeight = 20.sp,
                    color = if (active) palette.primary else palette.onSurfaceVariant,
                    fontWeight = if (active) FontWeight.Bold else FontWeight.Normal,
                    maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
        }
    }
}

internal enum class Mark {
    Home, Sliders, Flows, Back, Next, Down, Up, Add, Check, Cross, Power, Search, Trash,
    Server, Update, Timer, File, Link, Eye, Hidden, Branch, Expand, Scan, Edit
}

@Composable
internal fun Tool(
    mark: Mark, label: String, enabled: Boolean = true, tint: Color = palette.primary,
    onClick: () -> Unit
) {
    IconButton(onClick, enabled = enabled, modifier = Modifier.size(48.dp)
        .semantics { contentDescription = label }) {
        Glyph(mark, if (enabled) tint else palette.outline)
    }
}

@Composable
internal fun TileIcon(mark: Mark) {
    Box(Modifier.size(40.dp).clip(CircleShape).background(palette.primaryContainer),
        contentAlignment = Alignment.Center) {
        Glyph(mark, palette.primary)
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
                Mark.Home -> path(3,10, 12,3, 21,10, 21,20, 14,20, 14,14, 10,14, 10,20, 3,20, 3,10)
                Mark.Sliders -> {
                    path(3,7, 6,7); ring(9,7); path(12,7, 21,7)
                    path(3,17, 12,17); ring(15,17); path(18,17, 21,17)
                }
                Mark.Flows -> {
                    path(3,8, 20,8, 16,4)
                    path(21,16, 4,16, 8,20)
                }
                Mark.Back -> path(14,5, 7,12, 14,19)
                Mark.Next -> path(9,6, 15,12, 9,18)
                Mark.Expand -> path(6,9, 12,15, 18,9)
                Mark.Scan -> {
                    path(4,9, 4,4, 9,4); path(15,4, 20,4, 20,9)
                    path(4,15, 4,20, 9,20); path(15,20, 20,20, 20,15)
                    path(7,12, 17,12)
                }
                Mark.Edit -> {
                    path(4,16, 16,4, 20,8, 8,20, 4,20, 4,16)
                    path(13,7, 17,11)
                }
                Mark.Down -> { path(12,3, 12,21); path(5,14, 12,21, 19,14) }
                Mark.Up -> { path(12,21, 12,3); path(5,10, 12,3, 19,10) }
                Mark.Add -> { path(4,12, 20,12); path(12,4, 12,20) }
                Mark.Check -> path(4,12, 9,17, 20,6)
                Mark.Cross -> { path(6,6, 18,18); path(18,6, 6,18) }
                Mark.Power -> { arc(-52f, 284f, Offset(12f,13f), 8f); path(12,3, 12,12) }
                Mark.Search -> { ring(10,10,6.5f); path(15,15, 21,21) }
                Mark.Trash -> {
                    path(3,6, 21,6); path(6,6, 7,21, 17,21, 18,6)
                    path(9,6, 9,3, 15,3, 15,6); path(10,10, 10,16); path(14,10, 14,16)
                }
                Mark.Server -> {
                    for (y in listOf(4,14)) {
                        drawRoundRect(color, Offset(3f,y.toFloat()), Size(18f,6f),
                            CornerRadius(2f), style = line)
                        path(6,y+3, 7,y+3)
                    }
                }
                Mark.Update -> {
                    arc(-178f, 150f, Offset(12f,12f), 8f); path(15,9, 20,9, 20,4)
                    arc(2f, 150f, Offset(12f,12f), 8f); path(9,15, 4,15, 4,20)
                }
                Mark.Timer -> {
                    ring(12,14,7.5f); path(12,14, 15,11); path(10,2, 14,2); path(18,7, 20,5)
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
                    ring(6,5); ring(6,19); ring(18,5)
                    path(6,8, 6,16); path(18,8, 18,11, 6,15)
                }
            }
        }
    }
}
