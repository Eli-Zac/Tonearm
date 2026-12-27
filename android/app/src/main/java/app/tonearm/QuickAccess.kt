package app.tonearm

import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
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
import androidx.compose.ui.graphics.TransformOrigin
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import coil3.compose.AsyncImage
import coil3.request.allowHardware
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.animateOffsetAsState
import androidx.compose.animation.core.snap
import androidx.compose.animation.core.tween
import androidx.compose.foundation.gestures.detectDragGesturesAfterLongPress
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.unit.toSize
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.layout.positionInWindow
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.unit.IntOffset
import kotlin.math.roundToInt
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import uniffi.tonearm_android.QuickFolder
import uniffi.tonearm_android.QuickTile
import uniffi.tonearm_android.Tonearm as Core

/** Quick access changed here: Home's section reads it again. A sync that
 *  brings pins from another device bumps `Prefs.version`, which it reads
 *  again on too. */
object QuickAccess {
    var version by mutableIntStateOf(0)
        private set
    /** A tile is held: the page under Quick access stands still. */
    var holding by mutableStateOf(false)
        internal set
    private val main = android.os.Handler(android.os.Looper.getMainLooper())
    /** From any thread: the count moves on the main one. */
    fun changed() { main.post { version++ } }
    /** Whether a sync brought pins, or their order and folders. */
    fun syncedIn(keys: List<String>) = keys.any { it.startsWith("pin/") || it == "quick-access-layout" }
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
 * gives the menu; a pinned tile held and moved is dragged instead
 * (`TileDrag`).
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
    val first = read ?: return QuickAccessSkeleton()
    // Dropped in a new order, it shows at once; the core catches up and
    // the tiles are read again.
    var dropped by remember(first) { mutableStateOf<List<QuickTile>?>(null) }
    val tiles = dropped ?: first
    if (tiles.isEmpty()) return
    val drag = remember { TileDrag() }
    val holding = drag.active
    SideEffect { QuickAccess.holding = holding }
    DisposableEffect(Unit) { onDispose { QuickAccess.holding = false } }
    val scope = rememberCoroutineScope()
    val view = androidx.compose.ui.platform.LocalView.current
    // Where the shelf is in the window, for the held tile's raised copy,
    // and how wide, for a hold at either side to turn the page.
    var origin by remember { mutableStateOf(Offset.Zero) }
    var shelfWidth by remember { mutableFloatStateOf(0f) }
    val pinnedCount = tiles.indexOfFirst { !it.pinned }.let { if (it < 0) tiles.size else it }
    fun drop() {
        val a = drag.from
        val b = drag.to
        val into = drag.into
        drag.reset()
        if (a !in tiles.indices) return
        val folder = tiles.getOrNull(into)?.folder
        if (folder != null) {
            dropped = tiles.filterIndexed { i, _ -> i != a }
            scope.launch {
                val said = withContext(Dispatchers.IO) { runCatching { core.pinTileInto(a.toUInt(), folder.name) }.getOrDefault("") }
                if (said.isNotEmpty()) actions.notify(said)
                QuickAccess.changed()
                Prefs.syncSoon(core)
            }
        } else if (b in tiles.indices && b != a) {
            dropped = tiles.toMutableList().also { it.add(b, it.removeAt(a)) }
            scope.launch {
                withContext(Dispatchers.IO) { runCatching { core.movePinTile(a.toUInt(), b.toUInt()) } }
                QuickAccess.changed()
                Prefs.syncSoon(core)
            }
        }
    }
    val pages = (tiles.size + PER_PAGE - 1) / PER_PAGE
    // The folder open over Quick access, and where its tile was (0 to 1
    // across and down the grid), for it to grow out of and back into.
    var open by remember { mutableStateOf<OpenFolder?>(null) }
    var renaming by remember { mutableStateOf(false) }
    // Rows on the first page: a folder opens over exactly that much room.
    val rows = ((minOf(tiles.size, PER_PAGE) + 2) / 3).coerceAtLeast(1)
    val pager = rememberPagerState { pages }
    // The held tile aims among the tiles of the page shown, whichever page
    // it was picked up on.
    fun aimNow() {
        val lo = pager.currentPage * PER_PAGE
        val hi = minOf(lo + PER_PAGE, tiles.size)
        drag.aim(
            lo until minOf(hi, pinnedCount), lo until hi,
            { tiles.getOrNull(it)?.folder != null }, tiles.getOrNull(drag.from)?.folder != null,
        )
    }
    // Held a moment at either side, the shelf turns to the page that way,
    // and again after another moment there.
    val edge = with(LocalDensity.current) { 36.dp.toPx() }
    LaunchedEffect(drag.active) {
        var side = 0
        var since = 0L
        while (drag.active) {
            val x = drag.finger.x - origin.x
            val now = android.os.SystemClock.uptimeMillis()
            val at = when {
                x < edge -> -1
                x > shelfWidth - edge -> 1
                else -> 0
            }
            if (at != side) {
                side = at
                since = now
            }
            val to = pager.currentPage + side
            if (side != 0 && to in 0 until pages && now - since > 450) {
                pager.animateScrollToPage(to)
                since = android.os.SystemClock.uptimeMillis()
                aimNow()
            }
            kotlinx.coroutines.delay(40)
        }
    }
    Box(
        Modifier.fillMaxWidth().onGloballyPositioned {
            origin = it.positionInWindow()
            shelfWidth = it.size.width.toFloat()
        },
    ) {
        Column(Modifier.fillMaxWidth()) {
            // As every shelf's title (`shelf` in Ui.kt).
            Title(
                "Quick access", size = 20.sp, weight = FontWeight.Bold,
                modifier = Modifier.padding(start = 16.dp, end = 8.dp, top = 22.dp, bottom = 10.dp),
            )
            HorizontalPager(
                pager,
                contentPadding = PaddingValues(horizontal = 16.dp),
                pageSpacing = 12.dp,
                verticalAlignment = Alignment.Top,
                // A held tile turns the pages itself, from either side.
                userScrollEnabled = !drag.active,
                // Every page stays while a tile is held: the page it was
                // picked up on keeps its finger when turned away, and the
                // others know where their tiles are.
                beyondViewportPageCount = if (drag.active) pages else 0,
            ) { page ->
                val lo = page * PER_PAGE
                val onPage = tiles.drop(lo).take(PER_PAGE)
                val pinnedHere = lo until minOf(lo + onPage.size, pinnedCount)
                Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                    onPage.chunked(3).forEachIndexed { r, row ->
                        Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                            row.forEachIndexed { c, tile ->
                                val n = lo + r * 3 + c
                                val folder = tile.folder
                                val menu = {
                                    if (folder == null) actions.menu(tile.item)
                                    else folderMenu(core, folder) { renaming = true; open = OpenFolder(folder, TransformOrigin.Center) }
                                }
                                val held = n in pinnedHere
                                val slide by animateOffsetAsState(
                                    drag.shift(n),
                                    if (drag.active) tween(180, easing = slideEasing) else snap(),
                                    label = "tile slide",
                                )
                                val grow by animateFloatAsState(if (n == drag.into) 1.08f else 1f, label = "folder grow")
                                // Measured unmoved, the card slides inside.
                                Box(
                                    // Whole, not clipped: a tile half off the
                                    // shelf while its page turns keeps its place.
                                    Modifier.weight(1f).onGloballyPositioned {
                                        drag.cells[n] = Rect(it.positionInWindow(), it.size.toSize())
                                    }
                                        .then(
                                            if (!held) Modifier else Modifier.tileDrag(
                                                drag, n,
                                                onHold = { view.performHapticFeedback(android.view.HapticFeedbackConstants.LONG_PRESS) },
                                                onMove = { aimNow() },
                                                onStill = { menu() },
                                                onDrop = { drop() },
                                            ),
                                        ),
                                ) {
                                    val card = Modifier.fillMaxWidth().graphicsLayer {
                                        translationX = if (drag.active) slide.x else 0f
                                        translationY = if (drag.active) slide.y else 0f
                                        scaleX = grow
                                        scaleY = grow
                                        alpha = if (n == drag.from) 0f else 1f
                                    }
                                    if (folder == null) {
                                        QuickCard(tile, actions, card, held = held, quiet = { drag.quiet })
                                    } else {
                                        FolderCard(
                                            folder, card,
                                            onOpen = {
                                                if (!drag.quiet) {
                                                    renaming = false
                                                    open = OpenFolder(folder, TransformOrigin((c + 0.5f) / 3f, (r + 0.5f) / rows))
                                                }
                                            },
                                            onMenu = if (held) null else menu,
                                        )
                                    }
                                }
                            }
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
        // The held tile, lifted a little and riding on the finger.
        val heldTile = tiles.getOrNull(drag.from)
        val heldCell = drag.cells[drag.from]
        if (heldTile != null && heldCell != null) {
            val width = with(LocalDensity.current) { heldCell.width.toDp() }
            val lifted = Modifier
                .offset {
                    IntOffset(
                        (drag.finger.x - drag.grab.x - origin.x).roundToInt(),
                        (drag.finger.y - drag.grab.y - origin.y).roundToInt(),
                    )
                }
                .width(width)
                .graphicsLayer {
                    scaleX = 1.06f
                    scaleY = 1.06f
                    shadowElevation = 18.dp.toPx()
                    shape = Tonearm.tileShape
                    clip = true
                }
            val held = heldTile.folder
            if (held == null) QuickCard(heldTile, actions, lifted) else FolderCard(held, lifted, onOpen = {}, onMenu = null)
        }
        // The folder, over the title and grid and no further, so nothing
        // on Home moves: it grows out of its tile and shrinks back into it.
        val shown = open
        var last by remember { mutableStateOf<OpenFolder?>(null) }
        if (shown != null) last = shown
        androidx.compose.animation.AnimatedVisibility(
            visible = shown != null,
            modifier = Modifier.matchParentSize(),
            enter = androidx.compose.animation.scaleIn(
                androidx.compose.animation.core.spring(dampingRatio = 0.8f, stiffness = 500f),
                initialScale = 0.3f, transformOrigin = last?.origin ?: TransformOrigin.Center,
            ) + androidx.compose.animation.fadeIn(androidx.compose.animation.core.tween(120)),
            exit = androidx.compose.animation.scaleOut(
                androidx.compose.animation.core.tween(170), targetScale = 0.3f,
                transformOrigin = last?.origin ?: TransformOrigin.Center,
            ) + androidx.compose.animation.fadeOut(androidx.compose.animation.core.tween(170)),
        ) {
            val folder = last ?: return@AnimatedVisibility
            androidx.activity.compose.BackHandler { open = null }
            FolderPanel(
                folder.folder, rows, actions, core, renaming,
                onRenamed = { renaming = false; open = null },
                onClose = { open = null },
            )
        }
    }
}

/** A folder open over Quick access, and the point it grows from. */
private class OpenFolder(val folder: QuickFolder, val origin: TransformOrigin)

/**
 * A pinned tile held and dragged to a new place, as the queue's rows are
 * (`RowDrag`), across the grid: held, the tile lifts and rides on the
 * finger, and the tiles between it and where it would land slide along to
 * open its place. Held over the middle of a folder, the folder grows a
 * little and a drop puts the pin in it. Let go without moving, it gives
 * the tile's menu, as a long press did. Among the pinned tiles of every
 * page: held at either side, the shelf turns to the next page.
 */
private class TileDrag {
    /** The tile held, where it would land and the folder it would drop
     *  into, by tile number; -1 none. */
    var from by mutableIntStateOf(-1)
    var to by mutableIntStateOf(-1)
    var into by mutableIntStateOf(-1)
    /** The finger in the window, where it held the tile, and where in the
     *  tile it took hold: kept in the window, so it stays right while the
     *  pages slide under a still finger. */
    var finger by mutableStateOf(Offset.Zero)
    var start = Offset.Zero
    var grab = Offset.Zero
    /** Each tile's place in the window, by tile number. */
    val cells = mutableStateMapOf<Int, Rect>()
    /** Until when taps open nothing: through a hold, and the tap that can
     *  come with letting it go, however it ended. */
    var quietUntil = 0L
    val quiet get() = android.os.SystemClock.uptimeMillis() < quietUntil
    fun hush() { quietUntil = android.os.SystemClock.uptimeMillis() + 300 }

    val active get() = from >= 0

    /** How far tile [i] slides to open the held tile's place. */
    fun shift(i: Int): Offset {
        if (from < 0 || into >= 0 || i == from) return Offset.Zero
        val slot = when {
            to > from && i in (from + 1)..to -> i - 1
            to < from && i in to until from -> i + 1
            else -> i
        }
        val a = cells[i] ?: return Offset.Zero
        val b = cells[slot] ?: return Offset.Zero
        return b.topLeft - a.topLeft
    }

    /** Where the held tile is aimed: over the middle half of a folder it
     *  would go into, else the pinned tile under the finger, among
     *  [pinned] (the page's pinned tiles); [folderAt] says which tiles are
     *  folders, [isFolder] whether the held one is. */
    fun aim(pinned: IntRange, page: IntRange, folderAt: (Int) -> Boolean, isFolder: Boolean) {
        if (from < 0) return
        val at = finger
        val over = page.firstOrNull { cells[it]?.contains(at) == true }
        val cell = over?.let { cells[it] }
        if (over != null && cell != null && over != from && !isFolder && folderAt(over) &&
            cell.deflate(cell.width / 4).contains(at)
        ) {
            into = over
            to = from
            return
        }
        into = -1
        if (over != null && over in pinned) to = over
    }

    fun reset() {
        from = -1
        to = -1
        into = -1
    }
}

/** A pinned tile's side of a [TileDrag]: a long press holds it, and
 *  [onDrop] is told where it went once let go, or [onStill] when it was let
 *  go without ever moving off (one carried away and back is put down).
 *  The callbacks are read as they are now at each step: caught when the
 *  gesture started listening, a tile moved by an earlier drop kept the
 *  menu of the tile that was there before. */
@Composable
private fun Modifier.tileDrag(
    drag: TileDrag,
    tile: Int,
    onHold: () -> Unit,
    onMove: () -> Unit,
    onStill: () -> Unit,
    onDrop: () -> Unit,
): Modifier {
    val hold by rememberUpdatedState(onHold)
    val move by rememberUpdatedState(onMove)
    val still by rememberUpdatedState(onStill)
    val dropped by rememberUpdatedState(onDrop)
    return pointerInput(drag, tile) {
        val slop = 12.dp.toPx()
        var far = false
        detectDragGesturesAfterLongPress(
            onDragStart = { at ->
                drag.reset()
                drag.from = tile
                drag.to = tile
                drag.quietUntil = Long.MAX_VALUE
                drag.grab = at
                drag.finger = (drag.cells[tile]?.topLeft ?: Offset.Zero) + at
                drag.start = drag.finger
                far = false
                hold()
            },
            onDrag = { change, _ ->
                change.consume()
                // The tile's place now, as its page may have turned.
                drag.finger = (drag.cells[tile]?.topLeft ?: Offset.Zero) + change.position
                if ((drag.finger - drag.start).getDistance() > slop) far = true
                move()
            },
            onDragEnd = {
                drag.hush()
                when {
                    !far -> {
                        drag.reset()
                        still()
                    }
                    // Carried off and back to its own place: put down, no menu.
                    drag.to == drag.from && drag.into < 0 -> drag.reset()
                    else -> dropped()
                }
            },
            // Told also of a tile leaving the screen, held or not.
            onDragCancel = {
                val held = drag.from == tile
                drag.hush()
                drag.reset()
                // A finger that never moved: the tile's own tap took its release.
                if (held && !far) still()
            },
        )
    }
}

/** A folder held down: Rename (in its panel) or Delete folder, whose pins
 *  stay in Quick access. */
private fun folderMenu(core: Core, folder: QuickFolder, rename: () -> Unit) {
    Choices.open = ChoiceRequest(folder.name, listOf("Rename folder", "Delete folder"), -1) { picked ->
        if (picked == 0) {
            rename()
        } else {
            kotlin.concurrent.thread {
                runCatching { core.removePinFolder(folder.name) }
                QuickAccess.changed()
                Prefs.syncSoon(core)
            }
        }
    }
}

/** An open folder, the size of Quick access: its name where Quick
 *  access's title is (a text box while renaming), then its pins three by
 *  three in as many rows as the grid had, swiped page to page when more. */
@Composable
private fun FolderPanel(
    folder: QuickFolder,
    rows: Int,
    actions: Actions,
    core: Core,
    renaming: Boolean,
    onRenamed: () -> Unit,
    onClose: () -> Unit,
) {
    val perPage = rows * 3
    val pages = ((folder.items.size + perPage - 1) / perPage).coerceAtLeast(1)
    Column(
        Modifier.fillMaxSize().padding(horizontal = 8.dp).padding(top = 12.dp)
            .clip(Tonearm.panelShape).background(Tonearm.raised)
            // Taps on the panel's gaps stay on it.
            .clickable(remember { androidx.compose.foundation.interaction.MutableInteractionSource() }, indication = null) {},
    ) {
        Row(
            Modifier.fillMaxWidth().padding(start = 2.dp, end = 8.dp, top = 6.dp, bottom = 6.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Box(
                Modifier.size(40.dp).clip(CircleShape).combinedClickable(onClick = onClose),
                contentAlignment = Alignment.Center,
            ) { Icon(Icons.left, role = IconRole.Nav, tone = IconTone.Strong) }
            if (renaming) {
                var name by remember(folder.name) { mutableStateOf(folder.name) }
                val requester = remember { androidx.compose.ui.focus.FocusRequester() }
                LaunchedEffect(Unit) { requester.requestFocus() }
                Box(Modifier.weight(1f)) {
                    TextBox("Folder name", "Name the folder", name, modifier = Modifier.focusRequester(requester)) { name = it }
                }
                PillButton("Save", primary = true, modifier = Modifier.padding(start = 8.dp)) {
                    val to = name.trim()
                    if (to.isNotEmpty() && to != folder.name) {
                        kotlin.concurrent.thread {
                            runCatching { core.renamePinFolder(folder.name, to) }
                            QuickAccess.changed()
                            Prefs.syncSoon(core)
                        }
                    }
                    onRenamed()
                }
            } else {
                Title(folder.name, size = 20.sp, weight = FontWeight.Bold, modifier = Modifier.weight(1f).padding(start = 4.dp))
            }
        }
        val pager = rememberPagerState { pages }
        HorizontalPager(
            pager,
            contentPadding = PaddingValues(horizontal = 8.dp),
            pageSpacing = 12.dp,
            verticalAlignment = Alignment.Top,
        ) { page ->
            val onPage = folder.items.drop(page * perPage).take(perPage)
            Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                onPage.chunked(3).forEach { row ->
                    Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                        row.forEach { item -> QuickCard(QuickTile(item, true, null), actions, Modifier.weight(1f)) }
                        repeat(3 - row.size) { Spacer(Modifier.weight(1f)) }
                    }
                }
            }
        }
    }
}

/** A folder's tile: its first four covers two by two, how many pins are in
 *  it, and its name over the bottom with a folder in front, as a pin's. */
@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun FolderCard(folder: QuickFolder, modifier: Modifier, onOpen: () -> Unit, onMenu: (() -> Unit)?) {
    Box(
        modifier
            .aspectRatio(1f)
            .clip(Tonearm.tileShape)
            .background(Tonearm.raised)
            .combinedClickable(onClick = onOpen, onLongClick = onMenu),
    ) {
        val covers = folder.items.take(4).map { it.thumb.ifEmpty { null } }
        Column(Modifier.fillMaxSize(), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            for (r in 0 until 2) {
                Row(Modifier.weight(1f), horizontalArrangement = Arrangement.spacedBy(2.dp)) {
                    for (c in 0 until 2) {
                        val cover = covers.getOrNull(r * 2 + c)
                        Box(Modifier.weight(1f).fillMaxHeight().background(Tonearm.island)) {
                            if (cover != null) {
                                AsyncImage(model = cover, contentDescription = null, contentScale = ContentScale.Crop, modifier = Modifier.fillMaxSize())
                            }
                        }
                    }
                }
            }
        }
        Box(
            Modifier.fillMaxSize().background(
                Brush.verticalGradient(0.45f to Color.Transparent, 1f to Color(0xD9000000)),
            ),
        )
        Text(
            folder.items.size.toString(),
            modifier = Modifier.align(Alignment.TopEnd).padding(6.dp)
                .clip(Tonearm.barShape).background(Color(0xCC08080A)).padding(horizontal = 7.dp, vertical = 1.dp),
            style = TextStyle(fontFamily = Tonearm.font, fontSize = 11.sp, fontWeight = FontWeight.Bold, color = Color.White),
        )
        Row(
            Modifier.align(Alignment.BottomStart).fillMaxWidth().padding(start = 10.dp, end = 6.dp, bottom = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Icon(Icons.library, role = IconRole.Mark, tone = IconTone.Art)
            Spacer(Modifier.width(5.dp))
            Title(folder.name, size = 14.sp, color = Color.White, weight = FontWeight.Bold, modifier = Modifier.weight(1f))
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
                    repeat(3) { Bone(Modifier.weight(1f).aspectRatio(1f), Tonearm.tileShape) }
                }
            }
        }
    }
}

/** A square tile with the card corners, sized to its column: the art
 *  filling it (an artist's round, on a tile of the photo's own edge
 *  colour, so the round sits in its picture), darkening toward the
 *  bottom, where the title sits on it with an arrow, as YouTube Music's
 *  own quick picks do. A pin at the top when it is pinned. */
@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun QuickCard(
    tile: QuickTile,
    actions: Actions,
    modifier: Modifier,
    /** A pinned tile's hold drags it instead, giving the menu when let go
     *  where it was held; see `TileDrag`. */
    held: Boolean = false,
    /** Taps open nothing just after a hold. */
    quiet: () -> Boolean = { false },
) {
    val item = tile.item
    val round = item.round()
    var rim by remember(item.thumb) { mutableStateOf<Color?>(null) }
    val behind by androidx.compose.animation.animateColorAsState(rim ?: Tonearm.raised, tween(300), label = "rim")
    Box(
        modifier
            .aspectRatio(1f)
            .clip(Tonearm.tileShape)
            .background(behind)
            .combinedClickable(
                onClick = { if (!quiet()) actions.tap(item) },
                onLongClick = if (held) null else ({ actions.menu(item) }),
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
        val context = androidx.compose.ui.platform.LocalContext.current
        // A round's pixels are read for its edge colour, which a bitmap
        // kept on the graphics card can't give.
        val request = remember(model, round) {
            coil3.request.ImageRequest.Builder(context).data(model).apply {
                if (round) allowHardware(false)
            }.build()
        }
        AsyncImage(
            model = request,
            contentDescription = null,
            contentScale = ContentScale.Crop,
            onState = {
                if (it is coil3.compose.AsyncImagePainter.State.Success || it is coil3.compose.AsyncImagePainter.State.Error) {
                    loading = false
                }
                if (round && it is coil3.compose.AsyncImagePainter.State.Success) {
                    rim = rimColour(it.result.image)
                }
            },
            modifier = Modifier.fillMaxSize().then(if (round) Modifier.clip(CircleShape) else Modifier),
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
            // A soft shadow keeps it seen on a pale cover.
            Icon(
                Icons.pin,
                Modifier.align(Alignment.TopEnd).padding(8.dp),
                role = IconRole.Small,
                tone = IconTone.Art,
                filled = true,
                shadow = Shadow(Color(0x99000000), blurRadius = 6f),
            )
        }
        Row(
            Modifier.align(Alignment.BottomStart).fillMaxWidth().padding(start = 10.dp, end = 6.dp, bottom = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Title(item.title, size = 14.sp, color = Color.White, weight = FontWeight.Bold, modifier = Modifier.weight(1f))
            // The arrow says it opens a list; a song plays, so has none.
            if (item.videoId == null) Icon(Icons.right, role = IconRole.Small, tone = IconTone.Art)
        }
    }
}

/** The average colour of a picture's outer ring: what lies outside the
 *  round cut from it, so a tile of it carries the picture past the round. */
private fun rimColour(image: coil3.Image): Color? {
    val bitmap = (image as? coil3.BitmapImage)?.bitmap ?: return null
    val side = 24
    val small = runCatching { android.graphics.Bitmap.createScaledBitmap(bitmap, side, side, true) }.getOrNull() ?: return null
    var r = 0L
    var g = 0L
    var b = 0L
    var n = 0
    for (y in 0 until side) for (x in 0 until side) {
        if (x in 1 until side - 1 && y in 1 until side - 1) continue
        val pixel = small.getPixel(x, y)
        r += (pixel shr 16) and 0xFF
        g += (pixel shr 8) and 0xFF
        b += pixel and 0xFF
        n++
    }
    if (small !== bitmap) small.recycle()
    return Color((r / n).toInt(), (g / n).toInt(), (b / n).toInt())
}
