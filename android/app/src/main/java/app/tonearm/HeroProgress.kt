package app.tonearm

import androidx.compose.animation.core.CubicBezierEasing
import androidx.compose.animation.core.animateDpAsState
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.tween
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.material3.Text
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.coerceAtMost
import androidx.compose.ui.unit.dp
import kotlin.math.ceil

private val SIDE = 48.dp

/** What the pill takes of the clear room at its button's right end. The next
 *  button has as much of its own, and a 360 dp phone needs it to say
 *  "Downloading 12%" beside a page's other buttons. */
private val TRIM = 12.dp
private val OPENING = CubicBezierEasing(0.22f, 1f, 0.36f, 1f)

/**
 * A [HeroIcon] for something that takes a while, as the desktop's
 * `HeroProgress`. While `busy` the icon's own circle stretches into a pill,
 * saying what it does inside and how far it is round the edge, and closes
 * into the icon filled in once `done`. It takes at most the width it is given: `short`
 * where `label` doesn't fit, and stays a ring where neither does. `says` is
 * the state in full, for a screen reader.
 */
@Composable
fun HeroProgress(
    glyph: String,
    busy: Boolean,
    done: Boolean,
    progress: Float,
    label: String,
    short: String,
    percent: Int?,
    says: String,
    modifier: Modifier = Modifier,
    onClick: () -> Unit,
) = BoxWithConstraints(modifier, contentAlignment = Alignment.CenterStart) {
    val room = (maxWidth - SIDE + TRIM).coerceAtLeast(0.dp)
    val density = LocalDensity.current
    // Sized by the pill, not the system's text size, which would outgrow it.
    val style = with(density) {
        TextStyle(color = Tonearm.text, fontFamily = Tonearm.font, fontSize = 11.5.dp.toSp(), fontWeight = FontWeight.Medium)
    }
    val measurer = rememberTextMeasurer()
    val number = if (percent == null) "" else if (percent < 10) "0%" else "00%"
    fun wide(words: String, number: String): Dp {
        val text = listOf(words, number).filter { it.isNotEmpty() }.joinToString(" ")
        return if (text.isEmpty()) 0.dp else with(density) { ceil(measurer.measure(text, style, maxLines = 1).size.width.toFloat()).toDp() }
    }
    // Room for two digits from the start, so the words don't change at 10%.
    val fits = { words: String -> wide(words, if (percent == null) "" else "00%") <= room }
    val words = if (fits(label)) label else short
    val target = if (busy && fits(words)) wide(words, number) else 0.dp

    // What it last said, kept while it closes.
    var said by remember { mutableStateOf(words to percent) }
    if (busy) SideEffect { said = words to percent }
    val (saying, at) = if (busy) words to percent else said

    // The words fill the pill's straight part exactly, end to end, so they
    // are in its middle. Done, the ring fills before it closes.
    val open by animateDpAsState(target, tween(320, if (busy) 0 else 220, OPENING), label = "open")
    val stretch = open.coerceIn(0.dp, room)
    val far by animateFloatAsState(if (busy) progress else if (done) 1f else 0f, tween(220), label = "far")
    val ringed = busy || open > 0.5.dp
    val icon by animateFloatAsState(if (ringed) 0f else 1f, tween(120), label = "icon")
    val text by animateFloatAsState(if (busy) 1f else 0f, tween(160, if (busy) 100 else 0), label = "words")

    Box(
        Modifier.size(SIDE + (stretch - TRIM).coerceAtLeast(0.dp), SIDE).clip(Tonearm.iconShape).clickable(onClick = onClick)
            .semantics { contentDescription = says },
        contentAlignment = Alignment.CenterStart,
    ) {
        Box(Modifier.requiredSize(SIDE).alpha(icon), contentAlignment = Alignment.Center) {
            Icon(glyph, role = IconRole.Page, filled = done, tone = if (done) IconTone.On else IconTone.Idle)
        }
        if (ringed) {
            Box(Modifier.padding(start = (SIDE - IconRole.Page.size) / 2)) { DownloadRing(far, IconRole.Page, stretch) }
            Row(
                Modifier.padding(start = SIDE / 2).width(stretch).clipToBounds().alpha(text)
                    .clearAndSetSemantics {} // `says` has it.
                    .wrapContentWidth(Alignment.CenterHorizontally, unbounded = true),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                if (saying.isNotEmpty()) Text(saying, style = style, maxLines = 1, softWrap = false)
                if (at != null) {
                    // A space, as wide as the font's.
                    if (saying.isNotEmpty()) Spacer(Modifier.width(3.dp))
                    Odometer(at.toFloat(), 0, style.color, style.fontSize, FontWeight.Medium, even = true)
                    Text("%", style = style, maxLines = 1)
                }
            }
        }
    }
}
