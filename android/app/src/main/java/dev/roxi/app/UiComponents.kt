package dev.roxi.app

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.clickable
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.layout.*
import androidx.compose.material3.*
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.FilterQuality
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.drawscope.translate
import androidx.compose.ui.res.imageResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlin.math.roundToInt

internal val ink: Color @Composable get() = palette.onBackground
internal val warningInk: Color @Composable get() = if (isSystemInDarkTheme()) Color(0xffffbe64) else Color(0xffa65500)
internal val goodInk: Color @Composable get() = if (isSystemInDarkTheme()) Color(0xff8be0ae) else Color(0xff287b43)

// Each horizontal strip is artwork only. The labels and controls remain native.
internal enum class Scene(val strip: Int) { Rest(0), Alert(1), Welcome(2), Inspect(3) }

// The whole landscape, including the sky behind the system and app bars, scrolls
// with the page. Keep controls below the system insets and out of the artwork.
@Composable
internal fun IllustratedPage(
    scene: Scene, insets: PaddingValues, home: Boolean, content: @Composable (compact: Boolean) -> Unit
) {
    val image = ImageBitmap.imageResource(R.drawable.roxi_scenes)
    val bg = palette.background
    val dark = isSystemInDarkTheme()
    val scroll = rememberScrollState()
    val top = insets.calculateTopPadding()
    BoxWithConstraints(Modifier.fillMaxSize()) {
        val compact = maxHeight - top < 660.dp
        val crop = when {
            home && !compact -> .79f
            home -> .95f
            else -> .92f
        }
        val w = (image.width * crop).roundToInt()
        val h = image.height / Scene.entries.size
        val left = ((image.width - w) * .78f).roundToInt()
        val landscape = maxWidth * h / w

        Canvas(Modifier.matchParentSize()) {
            val bar = top.roundToPx()
            val width = size.width.roundToInt()
            val height = bar + landscape.roundToPx()
            if (width == 0 || height <= bar) return@Canvas
            val offset = scroll.value.toFloat()
            translate(top = -offset) {
                // Only extend the unoccupied strip of sky. The fox, sun and
                // horizon below it retain their original proportions.
                val sky = h / 40
                val split = bar + (sky * width.toFloat() / w).roundToInt()
                val y = scene.strip * h
                drawImage(image, IntOffset(left, y), IntSize(w, sky),
                    IntOffset.Zero, IntSize(width, split), filterQuality = FilterQuality.Low)
                drawImage(image, IntOffset(left, y + sky), IntSize(w, h - sky),
                    IntOffset(0, split), IntSize(width, height - split), filterQuality = FilterQuality.Medium)
                // Finish the fade before the image edge. Extend its solid color
                // beyond the last filtered row so it blends into the surface.
                val end = height + 4f
                val edge = bar / end
                val base = (height - 2f) / end
                val transparent = bg.copy(alpha = 0f)
                val tint = if (dark) Brush.verticalGradient(
                    0f to bg, edge * .50f to bg.copy(alpha = .92f),
                    edge to bg.copy(alpha = .69f), edge + (base - edge) * .43f to bg.copy(alpha = .29f),
                    edge + (base - edge) * .76f to bg.copy(alpha = .25f),
                    base to bg, 1f to bg, endY = end
                ) else Brush.verticalGradient(
                    0f to bg.copy(alpha = .8f), edge to transparent,
                    edge + (base - edge) * .9f to transparent, base to bg, 1f to bg, endY = end
                )
                drawRect(tint, size = Size(size.width, end))
            }
            // Keep the pinned title legible as the landscape moves underneath.
            drawRect(bg, size = Size(size.width, bar.toFloat()), alpha = (offset / 48.dp.toPx()).coerceIn(0f, 1f))
        }
        Column(Modifier.fillMaxSize().padding(insets).verticalScroll(scroll)) {
            Spacer(Modifier.height(landscape))
            content(compact)
        }
    }
}

@Composable
internal fun SectionHeading(text: String, modifier: Modifier = Modifier) {
    Text(text, modifier.semantics { heading() }, color = ink, fontWeight = FontWeight.Bold,
        fontSize = 21.sp, lineHeight = 29.sp)
}

@Composable
internal fun ActionButton(
    text: String, onClick: () -> Unit, modifier: Modifier = Modifier, enabled: Boolean = true,
    mark: Mark? = null, secondary: Boolean = false
) {
    Button(
        onClick = onClick, modifier = modifier.fillMaxWidth().heightIn(min = 62.dp),
        enabled = enabled, shape = fieldShape,
        colors = if (secondary) ButtonDefaults.filledTonalButtonColors(
            containerColor = palette.primaryContainer, contentColor = palette.onPrimaryContainer
        ) else ButtonDefaults.buttonColors(),
        contentPadding = PaddingValues(12.dp)
    ) {
        if (mark != null) {
            Glyph(mark, side = if (mark == Mark.Help) 30.dp else 26.dp)
            Spacer(Modifier.width(10.dp))
        }
        Text(text, fontSize = 20.sp, lineHeight = 25.sp, fontWeight = FontWeight.Bold)
    }
}

@Composable
internal fun PanelLine() = HorizontalDivider(Modifier.padding(horizontal = 12.dp), color = palette.outlineVariant)

@Composable
internal fun MenuRow(mark: Mark?, title: String, value: String = "", enabled: Boolean = true,
                     minHeight: Dp = 68.dp, onClick: () -> Unit) {
    Row(Modifier.fillMaxWidth().clickable(enabled, role = Role.Button, onClick = onClick)
        .heightIn(min = minHeight).padding(start = 19.dp, end = 14.dp, top = 12.dp, bottom = 12.dp),
        verticalAlignment = Alignment.CenterVertically) {
        if (mark != null) {
            Glyph(mark, if (enabled) ink else palette.outline, 28.dp)
            Spacer(Modifier.width(16.dp))
        }
        Text(title, Modifier.weight(1f), fontSize = 19.sp, fontWeight = FontWeight.SemiBold,
            color = if (enabled) palette.onSurface else palette.onSurfaceVariant)
        if (value.isNotEmpty()) {
            Text(value, Modifier.widthIn(max = 145.dp).padding(start = 6.dp), fontSize = 18.sp,
                maxLines = 2, overflow = androidx.compose.ui.text.style.TextOverflow.Ellipsis)
            Spacer(Modifier.width(6.dp))
        }
        Glyph(Mark.Next, if (enabled) ink else palette.outline, 21.dp)
    }
}
