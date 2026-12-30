package app.tonearm

import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.FastOutSlowInEasing
import androidx.compose.animation.core.tween
import androidx.compose.foundation.Image
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.requiredSize
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.runtime.withFrameNanos
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.shadow
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ColorFilter
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import uniffi.tonearm_android.DjRecord
import uniffi.tonearm_android.Item
import uniffi.tonearm_android.Page
import uniffi.tonearm_android.Shelf
import uniffi.tonearm_android.ShelfLayout

/** Today's Tonearm Mixes as they are made while Home is open. */
object DjMixes {
    /** How far they are, while they are being made. */
    var doing by mutableStateOf<String?>(null)

    /** The ones made since, in the place of those Home was opened with. */
    var shelf by mutableStateOf<Shelf?>(null)

    /** Home was fetched again: its own are the newest, unless they were made
     *  while the rest of it was on its way. Blocks. */
    fun loaded(page: Page, core: uniffi.tonearm_android.Tonearm) {
        doing = uniffi.tonearm_android.djDoing()
        val alone = page.shelves.any { it.layout == ShelfLayout.MIXES && it.items.size == 1 }
        shelf = if (alone && doing == null) core.djShelf() else null
    }
}

/** Home's day of Tonearm Mixes: Tonearm DJ's card, and the mixes in columns
 *  of three under it, as the Windows build's `DjShelf`. */
@Composable
fun DjShelf(shelf: Shelf, actions: Actions) {
    val lead = shelf.items.firstOrNull() ?: return
    val doing = DjMixes.doing
    val mixes = if (doing == null) shelf.items.drop(1) else emptyList()
    Column {
        SectionHeader(shelf.title, onShowAll = null)
        DjCard(lead, doing, actions)
        Spacer(Modifier.height(8.dp))
        when {
            doing != null -> SongPages(emptyList(), actions, tall = 3, coming = remember { uniffi.tonearm_android.djComing().toInt() }) {}
            mixes.isNotEmpty() -> Bones(shelf.blank) { SongPages(mixes, actions, tall = 3) { actions.tap(it) } }
            else -> Column(Modifier.padding(horizontal = 16.dp, vertical = 12.dp)) {
                val (title, line) = remember { uniffi.tonearm_android.djNoneYet() }
                Title(title)
                Dim(line)
            }
        }
    }
}

private val CARD = 176.dp
private val DISC = CARD * 1.42f

/** Tonearm DJ's card: a record cut from the covers of the day's mixes, which
 *  turns while it plays or mixes are being made (`doing`), over the covers'
 *  colours. */
@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun DjCard(item: Item, doing: String?, actions: Actions) {
    // Cut again once the mixes have changed.
    val record by produceState<DjRecord?>(null, doing, DjMixes.shelf) {
        value = withContext(Dispatchers.IO) { uniffi.tonearm_android.djRecord() }
    }
    val ground = Color(0xFF17171A)
    Box(
        Modifier.comesIn().padding(horizontal = 16.dp).fillMaxWidth().height(CARD).clip(Tonearm.panelShape).background(ground)
            .combinedClickable(onClick = { actions.tap(item) }, onLongClick = { actions.cardMenu(item) }),
    ) {
        Picture(record?.glow, Modifier.fillMaxSize().graphicsLayer { alpha = 0.17f }, steady = true)
        Record(record?.disc, doing != null || isPlayingList(item.browseId) && PlayState.running, Modifier.align(Alignment.TopEnd))
        // Dark behind the words.
        Box(Modifier.fillMaxSize().background(Brush.horizontalGradient(0f to ground.copy(alpha = 0.88f), 0.62f to ground.copy(alpha = 0f))))
        Box(Modifier.fillMaxSize().background(Brush.verticalGradient(0.45f to Color(0x000D0D0F), 1f to Color(0xCC0D0D0F))))
        Column(Modifier.align(Alignment.BottomStart).padding(start = 16.dp, end = 76.dp, bottom = 15.dp)) {
            Title(item.title, size = 24.sp, weight = FontWeight.Bold,
                color = if (isPlayingList(item.browseId)) Tonearm.accent else Tonearm.text)
            Dim(doing ?: item.subtitle)
        }
        Box(Modifier.align(Alignment.BottomEnd).padding(16.dp)) {
            PlayDisc(mixed = false, face = playFace(item.browseId)) {
                if (isPlayingList(item.browseId)) actions.togglePlay() else actions.playItem(item)
            }
        }
    }
}

/** The record, partly past the card's top and right, turning slowly. */
@Composable
private fun Record(disc: String?, turning: Boolean, modifier: Modifier) {
    val turn = remember { mutableFloatStateOf(0f) }
    // It starts and stops as a record does.
    val pace = remember { Animatable(0f) }
    val spins = turning && LocalPageInSight.current
    LaunchedEffect(spins) { pace.animateTo(if (spins) 1f else 0f, tween(900, easing = FastOutSlowInEasing)) }
    LaunchedEffect(spins || pace.value > 0f) {
        var last = 0L
        while (spins || pace.value > 0f) {
            withFrameNanos { now ->
                if (last != 0L) turn.floatValue = (turn.floatValue + (now - last) / 1e9f * 15f * pace.value) % 360f
                last = now
            }
        }
    }
    Box(
        modifier.offset(x = DISC * 0.18f, y = DISC * -0.27f).requiredSize(DISC)
            .shadow(24.dp, CircleShape).background(Color(0xFF0B0B0D)),
        contentAlignment = Alignment.Center,
    ) {
        Picture(disc, Modifier.fillMaxSize().graphicsLayer { rotationZ = turn.floatValue }, steady = true)
        // The light on it, which stays where it is. Turned a quarter, as a
        // sweep starts at the right.
        Box(
            Modifier.fillMaxSize().graphicsLayer { rotationZ = -90f }.background(
                Brush.sweepGradient(
                    0.117f to Color(0x00FFFFFF), 0.167f to Color(0x2EFFFFFF), 0.225f to Color(0x00FFFFFF),
                    0.586f to Color(0x00FFFFFF), 0.656f to Color(0x24FFFFFF), 0.725f to Color(0x00FFFFFF),
                ),
                CircleShape,
            ).border(1.dp, Color(0x1AFFFFFF), CircleShape),
        )
        Box(
            Modifier.size(DISC * 0.3f).background(Color(0xFF1C1C20), CircleShape).border(3.dp, Color(0x77000000), CircleShape),
            contentAlignment = Alignment.Center,
        ) {
            Image(painterResource(R.drawable.logo_tonearm), null, Modifier.size(DISC * 0.3f * 0.46f), contentScale = ContentScale.Fit, colorFilter = ColorFilter.tint(Color.White))
        }
    }
}
