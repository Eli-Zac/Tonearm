package app.tonearm

import androidx.compose.animation.core.tween
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ColorFilter
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import uniffi.tonearm_android.Item
import uniffi.tonearm_android.ItemKind
import uniffi.tonearm_android.Tonearm as Core

/** Episodes for later: under the Podcasts chip. */
private const val EPISODES = "VLSE"

/** Library's sort and list or grid, kept on the phone between visits. */
private object LibraryLook {
    private const val PREFS = "library"
    fun sort(context: android.content.Context) =
        context.getSharedPreferences(PREFS, 0).getInt("sort", 0)
    fun grid(context: android.content.Context) = context.getSharedPreferences(PREFS, 0).getBoolean("grid", false)
    fun save(context: android.content.Context, sort: Int, grid: Boolean) {
        context.getSharedPreferences(PREFS, 0).edit().putInt("sort", sort).putBoolean("grid", grid).apply()
    }
}

/** What the library's chips show. */
private enum class Shown(val label: String, val kind: ItemKind?) {
    All("All", null),
    Playlists("Playlists", ItemKind.PLAYLIST),
    /** Episodes for later and saved shows, as Spotify's Podcasts. */
    Podcasts("Podcasts", null),
    Albums("Albums", ItemKind.ALBUM),
    Artists("Artists", ItemKind.ARTIST),
    /** The songs saved on the phone, listed here as Spotify does. */
    Downloads("Downloads", null),
    /** A list of its own, and a chip only while Spotify is signed in. */
    Spotify("Spotify", null),
}

/**
 * The library as one list, kept between visits like `PageCache`'s pages:
 * every page of it read at once, so a filter or A to Z covers all of it
 * and not only the first page. Main thread only.
 */
fun forgetLibrary() = LibraryStore.clear()

private object LibraryStore {
    private const val FRESH_MS = 10 * 60_000L
    /** How many pages of the library to read at most. */
    private const val PAGES = 30

    var epoch = -1
        private set
    var items: List<Item>? = null
        private set
    private var at = 0L
    var index = 0
    var offset = 0
    /** Spotify's list, as last read. */
    var spotify: List<Item>? = null

    fun kept(epoch: Int): List<Item>? = items.takeIf { this.epoch == epoch }

    /** All of it, so the app reopens as if started anew (`Reopen`). */
    fun clear() {
        epoch = -1
        items = null
        at = 0L
        index = 0
        offset = 0
        spotify = null
    }

    fun fresh(epoch: Int) = kept(epoch) != null && System.currentTimeMillis() - at < FRESH_MS

    /** Reads the library off the main thread. */
    suspend fun load(core: Core, epoch: Int): List<Item> {
        val all = withContext(Dispatchers.IO) {
            val out = ArrayList<Item>()
            val seen = HashSet<String>()
            var page = core.library()
            var pages = 1
            while (true) {
                for (shelf in page.shelves) for (item in shelf.items) {
                    val key = item.browseId ?: item.videoId ?: item.title
                    if (seen.add(key)) out.add(item)
                }
                val next = page.continuation ?: break
                if (pages++ >= PAGES) break
                page = core.more(next)
            }
            out
        }
        if (this.epoch != epoch) {
            index = 0
            offset = 0
        }
        this.epoch = epoch
        items = all
        at = System.currentTimeMillis()
        return all
    }
}

/**
 * Library: the heading, chips to show only playlists, albums or artists,
 * Liked Music and Downloads as shortcuts side by side, a line to sort by,
 * then everything as rows, one look for all of it. It used to be the
 * landing page as it came, a carousel of cards with no title over a
 * list, with Downloads above both.
 */
@Composable
fun LibraryScreen(
    core: Core,
    actions: Actions,
    epoch: Int,
    buttons: @Composable RowScope.() -> Unit,
    onNew: () -> Unit,
    onSpotifySignIn: () -> Unit,
    onSignIn: () -> Unit,
    onOpenSettings: (String) -> Unit,
) {
    var items by remember(epoch) { mutableStateOf(LibraryStore.kept(epoch)) }
    var error by remember(epoch) { mutableStateOf<String?>(null) }
    var shown by rememberSaveable { mutableStateOf(Shown.All) }
    val context = androidx.compose.ui.platform.LocalContext.current
    // The orders are the core's, the same as on the computer.
    val orders = remember { core.libraryOrders() }
    var sort by remember { mutableStateOf(LibraryLook.sort(context).coerceIn(orders.indices)) }
    var grid by remember { mutableStateOf(LibraryLook.grid(context)) }
    LaunchedEffect(sort, grid) { LibraryLook.save(context, sort, grid) }
    val visit = LocalPageVisit.current
    val spotifyLinked = remember(visit) { core.connections().canvasLinked }
    // Signed in to YouTube Music: checked again as the library is.
    val signedIn = remember(epoch, visit) { core.signedIn() }
    if (!spotifyLinked) {
        LibraryStore.spotify = null
        if (shown == Shown.Spotify) shown = Shown.All
    }
    val onSpotify = shown == Shown.Spotify
    val onDownloads = shown == Shown.Downloads
    // The Downloads chip's playlists, albums and songs, read again as songs
    // land or go.
    val downloads = LocalDownloads.current
    var downloaded by remember { mutableStateOf<List<Item>?>(null) }
    LaunchedEffect(onDownloads, downloads.saved, downloads.lists) {
        if (!onDownloads) return@LaunchedEffect
        downloaded = withContext(Dispatchers.IO) { core.downloadsPage() }
            .shelves.flatMap { it.items }
    }
    // Plays from a song, the downloads after it next, as the Downloads page
    // does; a playlist or album opens.
    fun openDownload(rows: List<Item>, item: Item) {
        val songs = rows.filter { it.videoId != null }
        if (item.videoId == null) actions.tap(item) else actions.playList(songs, songs.indexOf(item))
    }
    var spotify by remember { mutableStateOf(LibraryStore.spotify) }
    var spotifyError by remember { mutableStateOf<String?>(null) }
    // Each try to load: Try again, or the phone coming back online, makes
    // another.
    var attempt by remember { mutableIntStateOf(0) }
    val retry = {
        error = null
        spotifyError = null
        attempt++
        Unit
    }
    RetryOnline(error != null || spotifyError != null) { retry() }
    // Read only once its chip is chosen. The core keeps it a few minutes.
    LaunchedEffect(onSpotify, attempt) {
        if (!onSpotify) return@LaunchedEffect
        try {
            spotify = withContext(Dispatchers.IO) { core.spotifyLibrary() }.also { LibraryStore.spotify = it }
            spotifyError = null
        } catch (e: Exception) {
            spotifyError = e.message ?: "Couldn't load your Spotify library"
        }
    }
    LaunchedEffect(epoch, attempt, visit) {
        // Signed out there is no library to read: the banner asks instead.
        if (!signedIn || LibraryStore.fresh(epoch)) return@LaunchedEffect
        try {
            items = LibraryStore.load(core, epoch)
            error = null
        } catch (e: Exception) {
            // What was shown stays up when a newer list will not load.
            if (items == null) error = e.message ?: "Couldn't load your library"
        }
    }
    val all = items.orEmpty()
    // The list the chip shows: YouTube Music's library, Spotify's, or the
    // downloads. Liked Music and Episodes for later are rows like the rest.
    val loaded = when {
        onSpotify -> spotify
        onDownloads -> downloaded
        else -> items
    }
    // What was shown stays up when a newer Spotify list will not load.
    val failure = when {
        onSpotify -> spotifyError.takeIf { spotify == null }
        onDownloads -> null
        else -> error
    }
    val rows = remember(all, spotify, downloaded, shown, sort) {
        val from = when {
            onSpotify -> spotify.orEmpty()
            onDownloads -> downloaded.orEmpty()
            else -> all
        }
        from.filter {
            when (shown) {
                Shown.Podcasts -> it.isPodcast()
                // Episodes for later is a podcast list, under Podcasts.
                Shown.Playlists -> it.kind == ItemKind.PLAYLIST && !it.isPodcast()
                else -> shown.kind == null || it.kind == shown.kind
            }
        }.let { list -> core.librarySorted(list, sort.toUInt()).map { list[it.toInt()] } }
    }

    val state = rememberLazyListState(LibraryStore.index, LibraryStore.offset)
    DisposableEffect(Unit) {
        onDispose {
            LibraryStore.index = state.firstVisibleItemIndex
            LibraryStore.offset = state.firstVisibleItemScrollOffset
        }
    }
    Box(Modifier.fillMaxSize()) {
    // The title and chips stay put as the list scrolls, as Spotify's.
    PinnedHeaderPage("library", state, header = {
        TabHeading("Library", trailing = buttons)
        LazyRow(
            contentPadding = PaddingValues(horizontal = 16.dp),
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            items(Shown.entries.filter { it != Shown.Spotify || spotifyLinked }) { s ->
                Chip(s.label, selected = s == shown) { shown = if (s == shown) Shown.All else s }
            }
        }
    }) {
    ArrivesAfter(loaded == null)
    LazyColumn(state = state, contentPadding = PaddingValues(bottom = 80.dp + LocalUnderPlayer.current)) {
        item(contentType = "space") { PinnedSpace() }
        // Not signed in: a way in from here, as on Windows.
        if (!signedIn) item(contentType = "signin") {
            SignInBanner(brandYouTube, R.drawable.logo_youtubemusic, "Sign in to YouTube Music",
                "Your library, playlists and liked songs here", "Sign in", onSignIn)
        }
        if (!spotifyLinked) item(contentType = "spotify") {
            SignInBanner(brandSpotify, R.drawable.logo_spotify, "Connect Spotify",
                "Your playlists here, synced with YouTube Music", "Connect", onSpotifySignIn)
        }
        // Signed out, YouTube Music's list has nothing to show: the banner
        // above stands for it.
        if (signedIn || onSpotify || onDownloads) item(contentType = "sort") {
            Row(
                Modifier.fillMaxWidth().padding(start = 8.dp, end = 8.dp, top = 14.dp, bottom = 4.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Row(
                    Modifier.height(40.dp).clip(Tonearm.iconShape)
                        .clickable {
                            Choices.open = ChoiceRequest("Sort by", orders, sort) { sort = it }
                        }
                        .padding(horizontal = 8.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Icon(Icons.sort, role = IconRole.Small)
                    Title(orders[sort], size = 14.sp, weight = FontWeight.SemiBold, modifier = Modifier.padding(start = 8.dp))
                }
                Spacer(Modifier.weight(1f))
                Box(
                    Modifier.size(40.dp).clip(Tonearm.iconShape).clickable { grid = !grid },
                    contentAlignment = Alignment.Center,
                ) {
                    val says = if (grid) "Show as a list" else "Show as a grid"
                    Icon(if (grid) Icons.viewList else Icons.viewGrid, Modifier.semantics { contentDescription = says })
                }
            }
        }
        if (onDownloads) item(contentType = "smart") { SmartDownloadsRow(core, onOpenSettings) }
        when {
            !signedIn && !onSpotify && !onDownloads -> {}
            failure != null -> item {
                LoadFailed(
                    failure,
                    onDownloads = { shown = Shown.Downloads },
                    onRetry = retry,
                )
            }
            // As many as fill the tallest screen, laid out as the library is.
            loaded == null && grid -> items(7) { line ->
                Bones { GridLine(List(3) { blankPage(line * 3 + it) }) { item, tile -> GridTile(item, tile, {}, null) } }
            }
            loaded == null -> items(16) { Bones { ItemRow(remember(it) { blankPage(it + 2) }, playing = false, onClick = {}) } }
            rows.isEmpty() -> item {
                Dim(
                    if (shown == Shown.All) "Nothing in your library yet." else "No ${shown.label.lowercase()} in your library.",
                    modifier = Modifier.padding(horizontal = 16.dp, vertical = 24.dp),
                )
            }
            grid -> items(rows.chunked(3), key = { line -> line.first().let { it.browseId ?: it.videoId ?: it.title } }, contentType = { "grid" }) { line ->
                GridLine(line) { item, tile ->
                    GridTile(
                        item, tile,
                        onClick = {
                            when {
                                onDownloads -> openDownload(rows, item)
                                onSpotify -> actions.open(item.browseId!!, null, item.title)
                                else -> actions.tap(item)
                            }
                        },
                        onLongClick = if (onSpotify) null else ({ actions.menu(item) }),
                    )
                }
            }
            else -> items(rows, key = { it.browseId ?: it.videoId ?: it.title }, contentType = { "row" }) { item ->
                if (onDownloads) {
                    SwipeRow(onQueue = if (item.videoId != null) ({ actions.addToQueue(item) }) else null) {
                        ItemRow(item, playing = false, onClick = { openDownload(rows, item) }, onPlay = { actions.menu(item) })
                    }
                } else if (onSpotify) {
                    // Only to open: Quick access and the menu would offer
                    // to play it.
                    ItemRow(item, playing = false, onClick = { actions.open(item.browseId!!, null, item.title) })
                } else {
                    // A song swipes right into the queue.
                    SwipeRow(onQueue = if (item.videoId != null) ({ actions.addToQueue(item) }) else null) {
                        ItemRow(item, playing = false, onClick = { actions.tap(item) }, onPlay = { actions.menu(item) })
                    }
                }
            }
        }
    }
    }
    FloatingButton("New", compact = scrollingDown(state), Modifier.align(Alignment.BottomEnd).padding(16.dp).padding(bottom = LocalUnderPlayer.current), onNew)
    }
}

/** Whether the list was last scrolled down, away from its top. */
@Composable
private fun scrollingDown(state: LazyListState): Boolean {
    var down by remember(state) { mutableStateOf(state.scrolledDown()) }
    // A few pixels of wobble under a resting finger don't count.
    val slop = with(LocalDensity.current) { 4.dp.roundToPx() }
    LaunchedEffect(state) {
        var index = state.firstVisibleItemIndex
        var offset = state.firstVisibleItemScrollOffset
        snapshotFlow { state.firstVisibleItemIndex to state.firstVisibleItemScrollOffset }.collect { (i, o) ->
            if (i == index && kotlin.math.abs(o - offset) < slop && !(i == 0 && o == 0)) return@collect
            down = !(i == 0 && o == 0) && (i > index || (i == index && o > offset))
            index = i
            offset = o
        }
    }
    return down
}



/** A service's sign in, offered in Library while it is not connected
 *  (YouTube Music, Spotify): the brand colour, its logo large and faint at
 *  the right, and a button, as the desktop's strip. */
@Composable
private fun SignInBanner(brand: Color, logo: Int, title: String, line: String, button: String, onConnect: () -> Unit) {
    Box(
        Modifier.padding(start = 16.dp, end = 16.dp, top = 16.dp).fillMaxWidth()
            .clip(Tonearm.panelShape).background(brand)
            .clickable(onClick = onConnect),
    ) {
        // In a box the banner's size, so the big faint logo never sets
        // its height.
        Box(Modifier.matchParentSize()) {
            Image(
                painterResource(logo), null,
                Modifier.align(Alignment.CenterEnd).offset(x = 36.dp).requiredSize(140.dp),
                colorFilter = ColorFilter.tint(Color.White.copy(alpha = 0.12f)),
            )
        }
        Row(Modifier.padding(16.dp), verticalAlignment = Alignment.CenterVertically) {
            Image(
                painterResource(logo), null, Modifier.size(40.dp),
                colorFilter = ColorFilter.tint(Color.White),
            )
            Spacer(Modifier.width(14.dp))
            WordsAndControl(Modifier.weight(1f), { PillButton(button, primary = true, onClick = onConnect) }, most = 0.4f) {
                Column {
                    Title(title, 17.sp, Color.White, FontWeight.Bold, lines = 3)
                    Title(line, 13.sp, Color.White.copy(alpha = 0.85f), FontWeight.Normal, lines = 3)
                }
            }
        }
    }
}

/** Episodes for later, or a saved show. */
private fun Item.isPodcast() =
    browseId == EPISODES || browseId?.startsWith("MPSP") == true || subtitle.startsWith("Podcast")

/** A made up playlist or album, which unlike a song has no length. */
private fun blankPage(seed: Int) = uniffi.tonearm_android.blankItem(seed.toUInt()).copy(duration = "")

/** Three of the grid's tiles side by side. */
@Composable
private fun GridLine(line: List<Item>, tile: @Composable (Item, Modifier) -> Unit) {
    Row(
        Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 6.dp),
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        line.forEach { tile(it, Modifier.weight(1f)) }
        repeat(3 - line.size) { Spacer(Modifier.weight(1f)) }
    }
}

/** One of the grid's covers, with its title and line under it. Artists
 *  are round, as in the list. */
@OptIn(androidx.compose.foundation.ExperimentalFoundationApi::class)
@Composable
private fun GridTile(item: Item, modifier: Modifier, onClick: () -> Unit, onLongClick: (() -> Unit)?) {
    Column(modifier.clip(Tonearm.rowShape).combinedClickable(onClick = onClick, onLongClick = onLongClick)) {
        androidx.compose.foundation.layout.BoxWithConstraints(Modifier.fillMaxWidth().aspectRatio(1f)) {
            Art(item.thumb, maxWidth, if (item.round()) androidx.compose.foundation.shape.CircleShape else Tonearm.artShape(maxWidth))
        }
        Title(item.title, size = 14.sp, modifier = Modifier.padding(top = 8.dp))
        Dim(item.line(), 12.sp, modifier = Modifier.padding(bottom = 6.dp))
    }
}
