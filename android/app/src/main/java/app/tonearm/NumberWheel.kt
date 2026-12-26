package app.tonearm

import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.snapping.rememberSnapFlingBehavior
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.Box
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
import kotlin.math.roundToInt

/** How tall one number of a [NumberWheel] is. */
val WheelRow = 44.dp
/** How many numbers it shows, the picked one in the middle. */
private const val WHEEL_ROWS = 5
/** How many times the numbers repeat: too many to reach an end by hand. */
private const val WHEEL_TURNS = 1000

/**
 * A number from 0 up to `count`, picked by scrolling it to the middle or
 * tapping it. The numbers go round, so the last is next to 0, and the phone
 * ticks as each one passes. `label` names it for a screen reader, which moves
 * it as a slider.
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
                haptics.performHapticFeedback(HapticFeedbackType.SegmentFrequentTick)
                pick(it % count)
            }
    }
    LazyColumn(
        modifier
            .height(WheelRow * WHEEL_ROWS)
            .fadeEdges(top = 0.4f, bottom = 0.6f)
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
                Modifier.fillMaxWidth().height(WheelRow).clickable(
                    interactionSource = remember { MutableInteractionSource() },
                    indication = null,
                ) { scope.launch { list.animateScrollToItem(at) } },
                contentAlignment = Alignment.Center,
            ) {
                Title("${at % count}", size = 22.sp, weight = FontWeight.SemiBold)
            }
        }
    }
}
