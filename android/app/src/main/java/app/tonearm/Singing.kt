package app.tonearm

import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.core.CubicBezierEasing
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.tween
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.foundation.background
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.semantics.ProgressBarRangeInfo
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.progressBarRangeInfo
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.setProgress
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.media3.session.MediaController
import kotlin.math.abs
import kotlinx.coroutines.delay
import uniffi.tonearm_android.setSingingLevel
import uniffi.tonearm_android.singingAvailable
import uniffi.tonearm_android.singingBadge
import uniffi.tonearm_android.singingLevel
import uniffi.tonearm_android.singingTrouble

/** Whether the singing can be turned down: not on another device's song,
 *  whose sound isn't made here. */
@Composable
fun singingHere(): Boolean = remember { singingAvailable() } && !CarLag.elsewhere

/** The room under the slider, where its badge goes. */
val SINGING_FOOT = 24.dp

/** Turns the singing down on every song, in the lyrics' corner. */
@Composable
fun SingingLevel(controller: MediaController, modifier: Modifier = Modifier) {
    var level by remember { mutableFloatStateOf(singingLevel()) }
    var trouble by remember { mutableStateOf("") }
    var badge by remember { mutableStateOf("") }
    // The core says when this song can't, and turns it back up where the
    // phone can't keep up.
    LaunchedEffect(Unit) {
        while (true) {
            val song = controller.currentMediaItem?.mediaId
            trouble = singingTrouble(song)
            badge = singingBadge(song)
            level = singingLevel()
            delay(500)
        }
    }
    LevelButton(level, Icons.lyrics, Icons.sparkle, "Singing volume", trouble, badge, modifier.padding(bottom = SINGING_FOOT)) {
        setSingingLevel(it)
        level = singingLevel()
    }
}

private val SIDE = 48.dp
private val TALL = 208.dp

/** How long it stays open once let go. */
private const val OPEN_MS = 2500L

/**
 * An icon button that stretches up into a tall slider, as the desktop's
 * LevelButton: press and drag it in one go, or tap it open. It fills from the
 * bottom, where its icon stays, and folds away once left alone or tapped off.
 * [mark] is a small glyph at the icon's top left, saying more of what it is
 * for; [note] is said beside it while it is open. [badge] is a tag under it
 * then, and fills the mark in as long as there is one.
 */
@Composable
private fun LevelButton(value: Float, icon: String, mark: String, name: String, note: String, badge: String, modifier: Modifier, onPick: (Float) -> Unit) {
    var open by remember { mutableStateOf(false) }
    var held by remember { mutableStateOf(false) }
    // The last press that was its own.
    var own by remember { mutableIntStateOf(0) }
    LaunchedEffect(Presses.count) { if (Presses.count != own) open = false }
    val t by animateFloatAsState(if (open) 1f else 0f, tween(320, easing = CubicBezierEasing(0.2f, 0.9f, 0.2f, 1f)), label = "level")
    val current by rememberUpdatedState(value)
    val pick by rememberUpdatedState(onPick)
    val haptics = LocalHapticFeedback.current
    LaunchedEffect(open, held, value) {
        if (open && !held) {
            delay(OPEN_MS)
            open = false
        }
    }
    Box(modifier, contentAlignment = Alignment.BottomEnd) {
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.Bottom) {
            AnimatedVisibility(open && note.isNotEmpty(), enter = fadeIn(), exit = fadeOut()) {
                Box(Modifier.widthIn(max = 200.dp).clip(Tonearm.panelShape).background(Tonearm.raised).padding(12.dp)) {
                    Dim(note, 13.sp, lines = 3)
                }
            }
            Box(
                Modifier
                    .width(SIDE)
                    .height(SIDE + (TALL - SIDE) * t)
                    .clip(Tonearm.iconShape)
                    .background(Tonearm.raised.copy(alpha = t))
                    .drawBehind {
                        val filled = size.height * value
                        drawRect(Tonearm.text.copy(alpha = t), Offset(0f, size.height - filled), Size(size.width, filled))
                    }
                    .semantics {
                        contentDescription = name
                        progressBarRangeInfo = ProgressBarRangeInfo(value, 0f..1f)
                        setProgress { pick(it.coerceIn(0f, 1f)); true }
                    }
                    .pointerInput(Unit) {
                        awaitEachGesture {
                            val down = awaitFirstDown()
                            down.consume()
                            own = Presses.count
                            held = true
                            val from = current
                            // From the foot, which stays where it is as it grows.
                            val start = size.height - down.position.y
                            var up = start
                            var last = from
                            var dragged = false
                            while (true) {
                                val change = awaitPointerEvent().changes.firstOrNull { it.id == down.id } ?: break
                                change.consume()
                                if (!change.pressed) break
                                up = size.height - change.position.y
                                if (!dragged && abs(up - start) <= viewConfiguration.touchSlop) continue
                                dragged = true
                                open = true
                                val next = (from + (up - start) / TALL.toPx()).coerceIn(0f, 1f)
                                if (next != last && (next == 0f || next == 1f)) haptics.performHapticFeedback(HapticFeedbackType.SegmentTick)
                                last = next
                                pick(next)
                            }
                            held = false
                            if (!dragged) {
                                if (open && up > SIDE.toPx()) pick((up / TALL.toPx()).coerceIn(0f, 1f)) else open = !open
                            }
                        }
                    },
                contentAlignment = Alignment.BottomCenter,
            ) {
                Box(Modifier.size(SIDE), contentAlignment = Alignment.Center) {
                    val covered = open && TALL * value > SIDE / 2
                    val tone = if (covered) IconTone.Dark else if (value < 1f) IconTone.On else if (open) IconTone.Strong else IconTone.Idle
                    Icon(icon, Modifier.offset(1.dp, 1.dp), role = IconRole.Secondary, tone = tone)
                    ArtGlyph(mark, 28.dp, Modifier.offset((-7).dp, (-7).dp), tone, filled = badge.isNotEmpty())
                }
            }
        }
        if (badge.isNotEmpty() && t > 0f) Tag(badge, Tonearm.text, Modifier.align(Alignment.BottomEnd).offset(y = SINGING_FOOT - 2.dp).alpha(t))
    }
}
