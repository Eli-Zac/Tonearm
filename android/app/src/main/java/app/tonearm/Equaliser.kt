package app.tonearm

import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.tween
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.awaitVerticalTouchSlopOrCancellation
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.gestures.verticalDrag
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.text.BasicText
import androidx.compose.foundation.text.TextAutoSize
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.input.pointer.PointerInputScope
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.TextUnit
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlin.math.abs
import uniffi.tonearm_android.EqualiserBand
import uniffi.tonearm_android.equaliserMove
import uniffi.tonearm_android.equaliserPick
import uniffi.tonearm_android.equaliserSave
import uniffi.tonearm_android.equaliserSwitch
import uniffi.tonearm_android.equaliserView

/** The equaliser's page in Settings, as the desktop's. */
@Composable
internal fun EqualiserPage() {
    var view by remember { mutableStateOf(equaliserView()) }
    Card {
        SwitchSetting(
            "Equaliser",
            view.on,
            Modifier.padding(20.dp),
            subtitle = "Shapes the sound of everything Tonearm plays here, on a Cast device too. Each of your devices keeps its own, to suit its speakers or headphones.",
        ) {
            equaliserSwitch(it)
            view = equaliserView()
        }
    }
    Card {
        Column {
            ChoiceSetting(
                "Preset",
                "A sound to start from. Move a band and it becomes your own, kept as Custom.",
                view.presets,
                view.preset.toInt(),
                Modifier.padding(20.dp),
            ) {
                equaliserPick(it.toUInt())
                view = equaliserView()
            }
            EqualiserBands(
                view.bands,
                view.on,
                Modifier.padding(horizontal = 20.dp).padding(bottom = 20.dp),
                onMove = { band, at ->
                    equaliserMove(band.toUInt(), at)
                    view = equaliserView()
                },
                onLetGo = { equaliserSave() },
            )
        }
    }
}

/**
 * The equaliser's bands: a knob each to drag up or down, heard as it moves,
 * on one line that shows the shape they make. A tap moves a band there, and
 * a double tap puts it back to 0. A drag sideways is left alone.
 */
@Composable
private fun EqualiserBands(
    bands: List<EqualiserBand>,
    on: Boolean,
    modifier: Modifier,
    onMove: (Int, Float) -> Unit,
    onLetGo: () -> Unit,
) {
    var held by remember { mutableStateOf(false) }
    val haptics = LocalHapticFeedback.current
    val shown = remember { bands.map { Animatable(it.at) } }
    bands.forEachIndexed { i, band ->
        LaunchedEffect(band.at) {
            if (held) {
                haptics.performHapticFeedback(HapticFeedbackType.SegmentTick)
                shown[i].snapTo(band.at)
            } else {
                shown[i].animateTo(band.at, tween(150))
            }
        }
    }
    val strength by animateFloatAsState(if (on) 1f else 0.5f, tween(120), label = "equaliser")
    val move by rememberUpdatedState(onMove)
    val letGo by rememberUpdatedState(onLetGo)
    Column(modifier.fillMaxWidth().alpha(strength)) {
        Row(Modifier.fillMaxWidth()) {
            bands.forEach { band ->
                Box(Modifier.weight(1f), contentAlignment = Alignment.Center) { BandText(band.value.removeSuffix(" dB"), 13.sp, Tonearm.text, FontWeight.SemiBold) }
            }
        }
        Canvas(
            Modifier.fillMaxWidth().height(208.dp)
                .pointerInput(Unit) {
                    detectTapGestures(
                        onDoubleTap = { move(bandAt(it.x, shown.size), 0.5f); letGo() },
                        onTap = { move(bandAt(it.x, shown.size), heightAt(it.y)); letGo() },
                    )
                }
                .pointerInput(Unit) {
                    awaitEachGesture {
                        val down = awaitFirstDown(requireUnconsumed = false)
                        val band = bandAt(down.position.x, shown.size)
                        // Away from its knob, a swipe scrolls the page.
                        if (abs(heightAt(down.position.y) - shown[band].value) * size.height > KnobReach.toPx()) return@awaitEachGesture
                        val drag = awaitVerticalTouchSlopOrCancellation(down.id) { change, _ -> change.consume() } ?: return@awaitEachGesture
                        held = true
                        move(band, heightAt(drag.position.y))
                        verticalDrag(drag.id) { change ->
                            move(band, heightAt(change.position.y))
                            change.consume()
                        }
                        held = false
                        letGo()
                    }
                },
        ) {
            val room = Room.toPx()
            val plot = size.height - 2 * room
            val column = size.width / shown.size
            fun x(i: Int) = (i + 0.5f) * column
            fun y(i: Int) = room + plot * (1f - shown[i].value)
            val middle = room + plot / 2
            val line = 1.dp.toPx()
            drawLine(Tonearm.line, Offset(0f, middle), Offset(size.width, middle), line)
            shown.indices.forEach { drawLine(Tonearm.line, Offset(x(it), room), Offset(x(it), room + plot), line) }
            val curve = Path().apply {
                moveTo(0f, y(0))
                lineTo(x(0), y(0))
                for (i in 1..shown.lastIndex) cubicTo(x(i) - column / 2, y(i - 1), x(i) - column / 2, y(i), x(i), y(i))
                lineTo(size.width, y(shown.lastIndex))
            }
            val under = Path().apply {
                addPath(curve)
                lineTo(size.width, middle)
                lineTo(0f, middle)
                close()
            }
            drawPath(under, Tonearm.accent, alpha = 0.16f)
            drawPath(curve, Tonearm.accent, style = Stroke(3.dp.toPx()))
            shown.indices.forEach { drawCircle(Color.White, 9.dp.toPx(), Offset(x(it), y(it))) }
        }
        Row(Modifier.fillMaxWidth()) {
            bands.forEach { band -> Box(Modifier.weight(1f), contentAlignment = Alignment.Center) { BandText(band.name, 12.sp, Tonearm.dim) } }
        }
    }
}

/** A band's name or value, smaller where a large text size leaves no room. */
@Composable
private fun BandText(text: String, size: TextUnit, color: Color, weight: FontWeight? = null) {
    BasicText(
        text,
        style = TextStyle(color = color, fontFamily = Tonearm.font, fontWeight = weight, fontFeatureSettings = Tonearm.figures),
        maxLines = 1,
        autoSize = TextAutoSize.StepBased(minFontSize = 6.sp, maxFontSize = size, stepSize = 0.5.sp),
    )
}

/** How far over or under a knob a finger still takes hold of it. */
private val KnobReach = 32.dp

/** Over and under the plot, for a knob at either end. */
private val Room = 14.dp

private fun PointerInputScope.bandAt(x: Float, bands: Int) = (x / size.width * bands).toInt().coerceIn(0, bands - 1)

private fun PointerInputScope.heightAt(y: Float): Float {
    val room = Room.toPx()
    return (1f - (y - room) / (size.height - 2 * room)).coerceIn(0f, 1f)
}
