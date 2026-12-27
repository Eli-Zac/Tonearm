package app.tonearm

import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.snap
import androidx.compose.animation.core.tween
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.scrollBy
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.LazyListItemInfo
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Text
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.input.pointer.PointerEventPass
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.flow.MutableSharedFlow
import uniffi.tonearm_android.Item
import uniffi.tonearm_android.OrderHistory
import uniffi.tonearm_android.ReorderDrag
import uniffi.tonearm_android.orderHistoryChanged
import uniffi.tonearm_android.orderHistoryStep
import uniffi.tonearm_android.reorderState
import kotlin.math.roundToInt

/** Asks the page of this playlist (its id, no "VL") to start Edit order,
 *  from the page's menu. */
object EditOrder {
    val flow = MutableSharedFlow<String>(extraBufferCapacity = 1)
}

/** A song row's height in Edit order. */
val ORDER_ROW = 64.dp
private const val KEY = "order-"

/**
 * Edit order on the playlist's own page, as the desktop's: the song rows
 * get handles and can be dragged into a new order, and a bar floats over
 * the list counting the songs moved, with Undo (the last drag), Discard
 * and Save. Nothing changes on YouTube Music until Save.
 *
 * [songs] are the page's songs in its order.
 */
class OrderEdit(val songs: List<Item>) {
    var drags by mutableStateOf(emptyList<ReorderDrag>())
        private set
    /** Undo and redo, the core's as the desktop's. */
    var history by mutableStateOf(OrderHistory(emptyList(), emptyList()))
        private set
    val state by derivedStateOf { reorderState(songs.size.toUInt(), drags) }
    val drag = RowDrag()
    var saving by mutableStateOf(false)
    val moved get() = state.moved.toInt()
    fun shown(): List<Item> = state.order.map { songs[it.toInt()] }

    /** The song at place [from] dropped at [to]. */
    fun dragged(from: Int, to: Int) {
        history = orderHistoryChanged(history, drags)
        drags = drags + ReorderDrag(from.toUInt(), to.toUInt())
    }

    /** Undo ([back]) or Redo. */
    fun step(back: Boolean) {
        val step = orderHistoryStep(history, drags, back) ?: return
        history = step.history
        drags = step.drags
    }

    /** A visible item's place among the songs, or -1 for anything else. */
    fun place(info: LazyListItemInfo): Int {
        val key = info.key as? String ?: return -1
        if (!key.startsWith(KEY)) return -1
        return state.order.indexOfFirst { "$KEY$it" == key }
    }
}

/** The page list's drag: a press on a song row's handle picks it up. */
@Composable
fun Modifier.orderDrag(edit: OrderEdit?, list: LazyListState): Modifier {
    if (edit == null) return this
    val rowPx = with(LocalDensity.current) { ORDER_ROW.toPx() }
    return rowDrag(edit.drag, list, rowPx, edit.songs.indices, enabled = !edit.saving, place = edit::place) { a, b ->
        edit.dragged(a, b)
    }
}

/** The song rows in their new order, each with its handle. */
fun LazyListScope.orderRows(edit: OrderEdit, rowPx: Float) {
    val order = edit.state.order
    itemsIndexed(edit.shown(), key = { i, _ -> "$KEY${order[i]}" }, contentType = { _, _ -> "order" }) { i, item ->
        OrderRow(
            item,
            was = edit.state.was.getOrElse(i) { -1 },
            modifier = Modifier.rowShift(edit.drag, i, rowPx),
        )
    }
}

/** The song being dragged, riding on the finger, over the list. */
@Composable
fun OrderLifted(edit: OrderEdit) {
    val item = edit.shown().getOrNull(edit.drag.from) ?: return
    val rowPx = with(LocalDensity.current) { ORDER_ROW.toPx() }
    OrderRow(item, was = -1, lifted = true, modifier = Modifier.liftedAt(edit.drag, rowPx))
}

/** The bar over the list: that the order is being edited, how many songs
 *  moved, Undo, Discard and Save. */
@Composable
fun OrderBar(edit: OrderEdit, bottom: Dp, modifier: Modifier = Modifier, onDiscard: () -> Unit, onSave: () -> Unit) {
    Row(
        modifier
            .padding(start = 8.dp, end = 8.dp, bottom = bottom + 12.dp)
            .fillMaxWidth()
            .graphicsLayer {
                shadowElevation = 16.dp.toPx()
                shape = Tonearm.panelShape
                clip = true
            }
            .background(Tonearm.raised)
            .border(1.dp, Tonearm.line, Tonearm.panelShape)
            .clickable(remember { MutableInteractionSource() }, indication = null) {}
            .padding(start = 16.dp, end = 8.dp, top = 8.dp, bottom = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Column(Modifier.weight(1f)) {
            Text("Editing the order", color = Tonearm.accent, fontFamily = Tonearm.font, fontWeight = FontWeight.SemiBold, fontSize = 12.sp)
            Text(
                when (edit.moved) {
                    0 -> "Drag by the handle"
                    1 -> "1 moved"
                    else -> "${edit.moved} moved"
                },
                color = if (edit.moved == 0) Tonearm.dim else Tonearm.text,
                fontFamily = Tonearm.font, fontWeight = FontWeight.SemiBold, fontSize = 15.sp, maxLines = 1,
            )
        }
        UndoRedo(
            canUndo = edit.history.past.isNotEmpty() && !edit.saving,
            canRedo = edit.history.undone.isNotEmpty() && !edit.saving,
            step = edit::step,
        )
        Spacer(Modifier.width(4.dp))
        PillButton(if (edit.moved == 0) "Close" else "Discard", modifier = Modifier.alpha(if (edit.saving) 0.35f else 1f)) {
            if (!edit.saving) onDiscard()
        }
        Spacer(Modifier.width(8.dp))
        PillButton("Save", primary = true, modifier = Modifier.alpha(if (edit.moved > 0 && !edit.saving) 1f else 0.35f)) {
            if (!edit.saving && edit.moved > 0) onSave()
        }
    }
}

/** A song in Edit order: its art, title and artist, "was N" when it was
 *  dragged from there, and the handle. */
@Composable
private fun OrderRow(item: Item, was: Int, lifted: Boolean = false, modifier: Modifier = Modifier) {
    Row(
        modifier
            .fillMaxWidth()
            .height(ORDER_ROW)
            .padding(horizontal = 8.dp)
            .raisedRow(lifted)
            .padding(start = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        val wide = item.thumb.contains("i.ytimg.com/vi")
        Art(item.thumb, 48.dp, Tonearm.artShape(48.dp), width = if (wide) 85.dp else 48.dp)
        Column(Modifier.weight(1f).padding(horizontal = 12.dp)) {
            Title(item.title, size = 15.sp, weight = FontWeight.Medium)
            val line = item.artist.ifEmpty { item.subtitle }
            if (line.isNotEmpty()) {
                Spacer(Modifier.height(2.dp))
                Dim(line, 13.sp)
            }
        }
        if (was >= 0) {
            Box(
                Modifier.clip(Tonearm.tagShape).background(Tonearm.accent.copy(alpha = 0.14f))
                    .padding(horizontal = 7.dp, vertical = 3.dp),
            ) {
                Text("was ${was + 1}", color = Tonearm.accent, fontFamily = Tonearm.font, fontWeight = FontWeight.SemiBold, fontSize = 11.sp)
            }
        }
        // The handle: two lines.
        Box(Modifier.size(48.dp), contentAlignment = Alignment.Center) {
            Canvas(Modifier.size(width = 18.dp, height = 10.dp)) {
                val w = 1.8.dp.toPx()
                for (y in listOf(w / 2, size.height - w / 2)) {
                    drawLine(if (lifted) Tonearm.text else Tonearm.dim, Offset(0f, y), Offset(size.width, y), w, StrokeCap.Round)
                }
            }
        }
    }
}
