package app.tonearm

import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.snapping.rememberSnapFlingBehavior
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.snapshotFlow
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.semantics.ProgressBarRangeInfo
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.progressBarRangeInfo
import androidx.compose.ui.semantics.setProgress
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.flow.drop
import kotlinx.coroutines.launch
import kotlin.math.abs
import kotlin.math.roundToInt

/** How tall one number of a [NumberWheel] is. */
private val WheelRow = 64.dp
/** How many numbers it shows, the picked one in the middle. */
private const val WHEEL_ROWS = 3
/** How tall the numbers of a [NumberWheel] are, without its label. */
val WheelHeight = WheelRow * WHEEL_ROWS
/** How many times the numbers repeat: too many to reach an end by hand. */
private const val WHEEL_TURNS = 1000

/**
 * A number from 0 up to `count`, picked by scrolling it to the middle or
 * tapping it, the ones beside it smaller and fainter the further they are. The
 * numbers go round, so the last is next to 0, and the phone ticks as each one
 * passes. `label` is over it, and names it for a screen reader, which moves it
 * as a slider.
 */
@Composable
fun NumberWheel(label: String, count: Int, value: Int, onPick: (Int) -> Unit, modifier: Modifier = Modifier) {
    val list = rememberLazyListState(initialFirstVisibleItemIndex = WHEEL_TURNS / 2 * count + value)
    val pick by rememberUpdatedState(onPick)
    val haptics = LocalHapticFeedback.current
    val scope = rememberCoroutineScope()
    val row = with(LocalDensity.current) { WheelRow.toPx() }
    LaunchedEffect(list, count, row) {
        snapshotFlow { list.firstVisibleItemIndex + (list.firstVisibleItemScrollOffset / row).roundToInt() }
            .drop(1)
            .collect {
                haptics.performHapticFeedback(HapticFeedbackType.SegmentTick)
                pick(it % count)
            }
    }
    Column(modifier, horizontalAlignment = Alignment.CenterHorizontally) {
        Dim(label, 13.sp, modifier = Modifier.clearAndSetSemantics {})
        LazyColumn(
            Modifier
                .height(WheelHeight)
                .clearAndSetSemantics {
                    contentDescription = label
                    progressBarRangeInfo = ProgressBarRangeInfo(value.toFloat(), 0f..(count - 1).toFloat())
                    setProgress { to ->
                        val by = to.roundToInt().coerceIn(0, count - 1) - value
                        scope.launch { list.scrollToItem(list.firstVisibleItemIndex + by) }
                        true
                    }
                },
            state = list,
            contentPadding = PaddingValues(vertical = WheelRow * (WHEEL_ROWS / 2)),
            flingBehavior = rememberSnapFlingBehavior(list),
            horizontalAlignment = Alignment.CenterHorizontally,
        ) {
            items(WHEEL_TURNS * count) { at ->
                Box(
                    Modifier.fillMaxWidth().height(WheelRow).graphicsLayer {
                        val away = abs(at - list.firstVisibleItemIndex - list.firstVisibleItemScrollOffset / row).coerceAtMost(1.5f)
                        alpha = 1f - 0.65f * away
                        scaleX = 1f - 0.3f * away
                        scaleY = scaleX
                    }.clickable(
                        interactionSource = remember { MutableInteractionSource() },
                        indication = null,
                    ) { scope.launch { list.animateScrollToItem(at) } },
                    contentAlignment = Alignment.Center,
                ) {
                    Title("${at % count}".padStart(2, '0'), size = 44.sp, weight = FontWeight.SemiBold, figures = true)
                }
            }
        }
    }
}
