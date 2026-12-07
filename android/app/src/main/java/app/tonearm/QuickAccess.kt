package app.tonearm

import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.pager.HorizontalPager
import androidx.compose.foundation.pager.rememberPagerState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.material3.Text
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Shadow
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import coil3.compose.AsyncImage
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import uniffi.tonearm_android.QuickTile
import uniffi.tonearm_android.Tonearm as Core

/** Quick access changed here: Home's section reads it again. A sync that
 *  brings pins from another device bumps `Prefs.version`, which it reads
 *  again on too. */
object QuickAccess {
    var version by mutableIntStateOf(0)
        private set
    private val main = android.os.Handler(android.os.Looper.getMainLooper())
    /** From any thread: the count moves on the main one. */
    fun changed() { main.post { version++ } }
    /** The tiles last shown, so Home coming back on screen draws them at
     *  once instead of nothing until they are read again, which made what
     *  is under them jump. Main thread only. */
    var shown: List<QuickTile> = emptyList()
    /** The changes `shown` was read after (`version`, `Prefs.version`):
     *  scrolled away and back with nothing changed, it isn't read again,
     *  so the tiles don't reshuffle under you. Main thread only. */
    var shownAt: Pair<Int, Int>? = null
}

/** Tiles on a page: three rows of three. */
private const val PER_PAGE = 9

/**
 * Quick access at the top of Home: the pins the desktop's side menu
 * lists, then YouTube Music's own picks for its Speed dial (its home's
 * "Listen again", which Home no longer shows as a shelf), three by three and
 * swiped page to page, as YouTube Music's app lays its own out, with the
 * titles on the covers (`QuickCard`). A tap opens or plays, a long press
 * gives the menu.
 */
@Composable
fun QuickAccessShelf(core: Core, actions: Actions) {
    // Null until the first read is in: then its bones hold the place, so
    // Home's shelves don't jump down when the tiles come.
    val read by produceState(QuickAccess.shown.takeIf { QuickAccess.shownAt != null }, QuickAccess.version, Prefs.version) {
        val at = QuickAccess.version to Prefs.version
        if (QuickAccess.shownAt == at && QuickAccess.shown.isNotEmpty()) return@produceState
        val found = withContext(Dispatchers.IO) { runCatching { core.quickAccessTiles() }.getOrDefault(emptyList()) }
        QuickAccess.shown = found
        QuickAccess.shownAt = at
        value = found
    }
    val tiles = read ?: return QuickAccessSkeleton()
    if (tiles.isEmpty()) return
    val pages = (tiles.size + PER_PAGE - 1) / PER_PAGE
    Column(Modifier.fillMaxWidth()) {
        // As every shelf's title (`shelf` in Ui.kt).
        Title(
            "Quick access", size = 20.sp, weight = FontWeight.Bold,
            modifier = Modifier.padding(start = 16.dp, end = 8.dp, top = 22.dp, bottom = 10.dp),
        )
        val pager = rememberPagerState { pages }
        HorizontalPager(
            pager,
            contentPadding = PaddingValues(horizontal = 16.dp),
            pageSpacing = 12.dp,
            verticalAlignment = Alignment.Top,
        ) { page ->
            val onPage = tiles.drop(page * PER_PAGE).take(PER_PAGE)
            Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                onPage.chunked(3).forEach { row ->
                    Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                        row.forEach { tile -> QuickCard(tile, actions, Modifier.weight(1f)) }
                        // A short last row keeps its cards the same size.
                        repeat(3 - row.size) { Spacer(Modifier.weight(1f)) }
                    }
                }
            }
        }
        if (pages > 1) {
            Row(
                Modifier.fillMaxWidth().padding(top = 12.dp),
                horizontalArrangement = Arrangement.Center,
            ) {
                repeat(pages) { i ->
                    Box(
                        Modifier.padding(horizontal = 4.dp).size(6.dp).clip(CircleShape)
                            .background(if (i == pager.currentPage) Tonearm.text else Tonearm.faint),
                    )
                }
            }
        }
    }
}

/** Quick access while its tiles are first read: its title, and three rows
 *  of three square bones in the tiles' places, the same size and spacing. */
@Composable
private fun QuickAccessSkeleton() {
    Column(Modifier.fillMaxWidth()) {
        Title(
            "Quick access", size = 20.sp, weight = FontWeight.Bold,
            modifier = Modifier.padding(start = 16.dp, end = 8.dp, top = 22.dp, bottom = 10.dp),
        )
        Column(Modifier.padding(horizontal = 16.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
            repeat(3) {
                Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                    repeat(3) { Bone(Modifier.weight(1f).aspectRatio(1f), RoundedCornerShape(Tonearm.radius)) }
                }
            }
        }
    }
}

/** A square tile with the card corners, sized to its column: the art
 *  filling it (an artist's round, on the tile), darkening toward the
 *  bottom, where the title sits on it with an arrow, as YouTube Music's
 *  own quick picks do. A pin at the top when it is pinned. */
@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun QuickCard(tile: QuickTile, actions: Actions, modifier: Modifier) {
    val item = tile.item
    Box(
        modifier
            .aspectRatio(1f)
            .clip(RoundedCornerShape(Tonearm.radius))
            .background(Tonearm.raised)
            .combinedClickable(
                onClick = { actions.tap(item) },
                onLongClick = { actions.menu(item) },
            ),
    ) {
        // A bone sweeps where the cover is coming, as on every other cover
        // (`Art`), stopping after a while if it never comes.
        val model = item.thumb.ifEmpty { null }
        var loading by remember(model) { mutableStateOf(model != null) }
        LaunchedEffect(model) {
            kotlinx.coroutines.delay(8000)
            loading = false
        }
        if (loading) Bone(Modifier.matchParentSize(), androidx.compose.ui.graphics.RectangleShape)
        AsyncImage(
            model = model,
            contentDescription = null,
            contentScale = ContentScale.Crop,
            onState = {
                if (it is coil3.compose.AsyncImagePainter.State.Success || it is coil3.compose.AsyncImagePainter.State.Error) {
                    loading = false
                }
            },
            modifier = Modifier.fillMaxSize().then(if (item.round()) Modifier.clip(CircleShape) else Modifier),
        )
        // Dark from about halfway down, so white words read on any cover.
        Box(
            Modifier.fillMaxSize().background(
                Brush.verticalGradient(
                    0.45f to Color.Transparent,
                    1f to Color(0xD9000000),
                ),
            ),
        )
        if (tile.pinned) {
            // Regular: the fill font is cut down and has no pin. A soft
            // shadow keeps it seen on a pale cover.
            Text(
                Icons.pin,
                modifier = Modifier.align(Alignment.TopEnd).padding(8.dp),
                style = TextStyle(
                    fontFamily = Icons.regular, fontSize = 18.sp, lineHeight = 18.sp, color = Color.White,
                    shadow = Shadow(Color(0x99000000), blurRadius = 6f),
                ),
            )
        }
        Row(
            Modifier.align(Alignment.BottomStart).fillMaxWidth().padding(start = 10.dp, end = 6.dp, bottom = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Title(item.title, size = 14.sp, color = Color.White, weight = FontWeight.Bold, modifier = Modifier.weight(1f))
            // The arrow says it opens a list; a song plays, so has none.
            if (item.videoId == null) Icon(Icons.right, size = 16.sp, color = Color.White)
        }
    }
}
