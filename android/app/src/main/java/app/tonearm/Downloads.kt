package app.tonearm

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.PathMeasure
import androidx.compose.ui.graphics.Shape
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.withContext
import uniffi.tonearm_android.DownloadStart
import uniffi.tonearm_android.DownloadStep
import uniffi.tonearm_android.Item
import uniffi.tonearm_android.PageDownload
import uniffi.tonearm_android.Tonearm as Core

/** The Downloads page's route id, in a tab's stack like any page. */
const val DOWNLOADS_ROUTE = "tonearm:downloads"

/** Which songs are on the phone, and which are on their way and how far.
 *  One for the app, each part watched by itself: how far a song has got
 *  changes a few times a second, and redraws only what shows it. */
@Stable
class DownloadState {
    var saved by mutableStateOf(emptySet<String>())
    var busy by mutableStateOf(emptyMap<String, Float>())
    /** The page ids of the playlists and albums downloaded whole. */
    var lists by mutableStateOf(emptySet<String>())
    /** How many Spotify songs are still to be found before they download. */
    var finding by mutableStateOf(0)
    /** What those on their way wait for, "Waiting for Wi-Fi" say, or empty. */
    var waiting by mutableStateOf("")
    /** The core's count of changes when these were read. */
    var version by mutableStateOf(0uL)

    fun isSaved(id: String?) = id != null && id in saved

    /** What is on its way, or null with nothing to come. */
    fun coming(): String? = when {
        busy.isEmpty() && finding == 0 -> null
        waiting.isNotEmpty() -> "$waiting • ${busy.size + finding} to go"
        else -> "Downloading • ${busy.size + finding} to go"
    }
}

/** Whether a song is saved, and how far it has got if it is on its way. */
@Composable
fun downloadOf(videoId: String): Pair<Boolean, Float?> {
    val downloads = LocalDownloads.current
    val mark by remember(downloads, videoId) { derivedStateOf { downloads.isSaved(videoId) to downloads.busy[videoId] } }
    return mark
}

/** The download marks, for any row or header that shows them. */
val LocalDownloads = compositionLocalOf { DownloadState() }

/**
 * Keeps the download marks current: the core bumps a counter whenever a
 * download starts, moves on, ends or is removed, and this reads the marks
 * again when it moves, as Now Playing polls playback. What finished or
 * failed goes to `onNote`, as the desktop's toasts.
 */
@Composable
fun rememberDownloads(core: Core, onNote: (String) -> Unit): DownloadState {
    val state = remember { DownloadState() }
    val note by rememberUpdatedState(onNote)
    val context = androidx.compose.ui.platform.LocalContext.current
    // Downloads under way hold the app up, so they finish with it closed.
    val downloading by remember { derivedStateOf { (state.busy.isNotEmpty() || state.finding > 0) && state.waiting.isEmpty() } }
    LaunchedEffect(downloading) { if (downloading) DownloadService.start(context) }
    LaunchedEffect(core) {
        var seen = 0uL
        while (true) {
            if (core.downloadsVersion() != seen) {
                val notes = withContext(Dispatchers.IO) {
                    val marks = core.downloadMarks()
                    seen = marks.version
                    val (saved, busy, lists) = Triple(marks.saved.toSet(), marks.busy.associate { it.videoId to it.progress }, marks.lists.toSet())
                    androidx.compose.runtime.snapshots.Snapshot.withMutableSnapshot {
                        state.saved = saved
                        state.busy = busy
                        state.lists = lists
                        state.waiting = marks.waiting
                        state.finding = marks.finding.toInt()
                        state.version = marks.version
                    }
                    core.takeDownloadNotes()
                }
                // A batch says one thing when it ends; the latest is enough.
                notes.lastOrNull()?.let { note(it) }
            }
            delay(300)
        }
    }
    return state
}

/** Downloads asked for that won't fit on the phone: asked about first. */
object NoRoom {
    internal class Ask(val why: String, val download: (anyway: Boolean) -> DownloadStart)

    internal var ask by mutableStateOf<Ask?>(null)

    /** Starts a download, or asks. Gives what to tell the user. */
    fun start(download: (anyway: Boolean) -> DownloadStart): String? {
        val start = download(false)
        val why = start.noRoom ?: return start.told
        ask = Ask(why, download)
        return null
    }
}

/** Asks before downloading what won't fit. `run` does the download. */
@Composable
fun NoRoomDialog(run: (() -> String?) -> Unit) {
    val ask = NoRoom.ask ?: return
    ConfirmDialog(
        title = "Not enough space",
        text = ask.why,
        confirm = "Download anyway",
        onDismiss = { NoRoom.ask = null },
        onConfirm = {
            NoRoom.ask = null
            run { ask.download(true).told }
        },
    )
}

/**
 * A ring that fills clockwise as a song downloads, as the desktop's
 * `DownloadRing`: a faint track, the accent over the part done. Drawn as the
 * icon font's own circle at the role's size (a 96-unit radius and a 16-unit
 * line in a 256-unit box), so it is as big and as heavy as the glyph it
 * stands in for. `stretch` draws its two halves that far apart, joined by
 * straight lines: a pill of the same height, line and ends, still filling
 * clockwise from the top of its left end.
 */
@Composable
fun DownloadRing(progress: Float, role: IconRole, stretch: Dp = 0.dp) {
    val whole = remember { Path() }
    val done = remember { Path() }
    val along = remember { PathMeasure() }
    Canvas(Modifier.size(role.size + stretch, role.size)) {
        val radius = size.height * 96 / 256
        val line = size.height / 16
        val middle = size.height / 2
        val (left, right) = middle to size.width - middle
        whole.rewind()
        whole.moveTo(left, middle - radius)
        whole.lineTo(right, middle - radius)
        whole.arcTo(Rect(Offset(right, middle), radius), -90f, 180f, false)
        whole.lineTo(left, middle + radius)
        whole.arcTo(Rect(Offset(left, middle), radius), 90f, 180f, false)
        drawPath(whole, Tonearm.faint, style = Stroke(line))
        if (progress <= 0f) return@Canvas
        along.setPath(whole, false)
        done.rewind()
        along.getSegment(0f, along.length * progress.coerceAtMost(1f), done)
        drawPath(done, Tonearm.accent, style = Stroke(line, cap = StrokeCap.Round))
    }
}

/**
 * A song row's download slot, beside its length: the filled download icon
 * once saved, a ring while it downloads, empty otherwise. Always the same
 * width, so a mark coming or going moves nothing.
 */
@Composable
fun DownloadMark(videoId: String) {
    Box(Modifier.padding(start = 8.dp).width(18.dp), contentAlignment = Alignment.Center) {
        val (saved, busy) = downloadOf(videoId)
        when {
            saved -> Icon(Icons.download, role = IconRole.Mark, filled = true, tone = IconTone.On)
            busy != null -> DownloadRing(busy, IconRole.Mark)
        }
    }
}

/**
 * A page's download button, in the row under its title beside the heart:
 * the plain icon to save every song, a pill saying how far it is while they
 * download, filled in once all are, as a downloaded song's mark: a tick is
 * the save button's.
 */
@Composable
fun HeaderDownload(pageId: String?, songs: List<Item>, modifier: Modifier = Modifier, onTap: (DownloadStep) -> Unit) {
    val downloads = LocalDownloads.current
    val ids = remember(songs) { songs.mapNotNull { it.videoId } }
    // A Spotify playlist's songs get theirs as they are found.
    val toFind = ids.isEmpty() && songs.isNotEmpty() && pageId?.startsWith("spotify:") == true
    if (ids.isEmpty() && !toFind) return
    // The core's rule and words, asked again as the marks move. Kept while
    // more of a long page comes in, so the pill doesn't close and open.
    val core = LocalContext.current.tonearmCore
    var now by remember(pageId) { mutableStateOf<PageDownload?>(null) }
    LaunchedEffect(ids, pageId, downloads.version) {
        now = withContext(Dispatchers.IO) { core.pageDownload(pageId, ids) }
    }
    HeroProgress(
        Icons.download,
        busy = now?.step == DownloadStep.COMING,
        done = now?.step == DownloadStep.SAVED,
        progress = now?.far ?: 0f,
        label = now?.label.orEmpty(),
        short = now?.short.orEmpty(),
        percent = now?.percent?.toInt(),
        says = now?.words ?: "Download",
        modifier = modifier,
        onClick = { (now?.step ?: DownloadStep.NOT_YET.takeIf { toFind })?.let(onTap) },
    )
}

/** Downloads' art: the download icon on a tile of the accent, as the
 *  desktop's icon tile for the Downloads page. */
@Composable
fun DownloadsTile(size: Dp, shape: Shape = Tonearm.artShape(size)) {
    Box(
        Modifier.size(size).clip(shape).background(
            Brush.linearGradient(listOf(Tonearm.accent, Color(0xFF7A5CFF))),
        ),
        contentAlignment = Alignment.Center,
    ) {
        ArtGlyph(Icons.download, box = size, filled = true, tone = IconTone.Art)
    }
}

/** Over the downloads: smart downloads to turn on, or what is on its way, and
 *  the way to Downloads in Settings. On, their songs are a row of their own
 *  under this one, so it goes by another name. */
@Composable
fun SmartDownloadsRow(core: Core, onOpenSettings: (String) -> Unit) {
    val choices = remember { core.smartDownloadsChoices() }
    val off = choices.selected == 0u
    val picks = if (off) "Off • Your music, ready offline"
    else "Smart downloads • ${choices.names[choices.selected.toInt()]}"
    val downloads = LocalDownloads.current
    val coming by remember(downloads) { derivedStateOf { downloads.coming() } }
    Box(Modifier.padding(horizontal = 16.dp, vertical = 8.dp)) {
        SubpageRow(
            if (off) "Smart downloads" else "Download settings",
            if (off) picks else coming ?: picks,
            icon = if (off) Icons.sparkle else Icons.download,
        ) { onOpenSettings(SettingsPages.downloads) }
    }
}

/**
 * The Downloads page, as the desktop's: the playlists and albums downloaded
 * whole, then every song saved on the phone, newest first, as a playlist.
 * Read from the phone alone, so it opens and plays with no connection.
 * Shuffle and the round play button as on any page; a long press offers
 * "Remove download".
 */
@Composable
fun DownloadsScreen(core: Core, actions: Actions, onOpenSettings: (String) -> Unit, onBack: () -> Unit) {
    val downloads = LocalDownloads.current
    // Read again as songs land or go; the list keeps its place meanwhile.
    var songs by remember { mutableStateOf<List<Item>?>(null) }
    var lists by remember { mutableStateOf<List<Item>>(emptyList()) }
    var summary by remember { mutableStateOf("") }
    // A row swiped left: its download, asked about first.
    var removing by remember { mutableStateOf<Item?>(null) }
    LaunchedEffect(downloads.saved, downloads.lists) {
        val (page, line) = withContext(Dispatchers.IO) { core.downloadsPage() to core.downloadsSummary() }
        val (single, whole) = page.shelves.flatMap { it.items }.partition { it.videoId != null }
        songs = single
        lists = whole
        summary = line
    }
    Box(Modifier.fillMaxSize()) {
        val list = songs
        val listState = rememberLazyListState()
        ArrivesAfter(list == null)
        LazyColumn(Modifier.fillMaxSize(), state = listState, contentPadding = PaddingValues(bottom = 24.dp + LocalUnderPlayer.current)) {
            item(contentType = "header") {
                Column(Modifier.fillMaxWidth().statusBarsPadding().padding(top = 56.dp)) {
                    Row(
                        Modifier.padding(horizontal = 16.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        DownloadsTile(112.dp)
                        Column(Modifier.weight(1f).padding(start = 16.dp)) {
                            Title("Downloads", size = 30.sp, weight = FontWeight.ExtraBold)
                            Dim(summary.ifEmpty { " " }, 14.sp, modifier = Modifier.padding(top = 4.dp))
                        }
                    }
                    // As every page's row: shuffle and the round play button
                    // at the right end. Nothing to play, nothing shown, but
                    // the row keeps its height.
                    Row(
                        Modifier.fillMaxWidth().height(72.dp).padding(start = 4.dp, end = 16.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Spacer(Modifier.weight(1f))
                        if (!list.isNullOrEmpty()) {
                            if (list.size > 1) HeroIcon(Icons.shuffle) { actions.playList(list.shuffled(), 0, all = true) }
                            Spacer(Modifier.width(8.dp))
                            RoundButton(Icons.play, accent = true, size = 56.dp) { actions.playList(list, 0, all = true) }
                        }
                    }
                    SmartDownloadsRow(core, onOpenSettings)
                }
            }
            if (lists.isNotEmpty()) item(contentType = "lists") {
                SectionHeader("Playlists and albums", onShowAll = null)
                CardRow(lists, actions)
                SectionHeader("Songs", onShowAll = null)
            }
            when {
                list == null -> items(6) { BlankRow(it) }
                list.isEmpty() -> item {
                    Box(Modifier.fillMaxWidth().padding(32.dp), contentAlignment = Alignment.Center) {
                        Dim("Download songs, albums and playlists from their menus or page headers to play them here, even offline.",
                            15.sp, lines = 4)
                    }
                }
                else -> itemsIndexed(list, key = { _, it -> it.videoId!! }, contentType = { _, _ -> "row" }) { i, item ->
                    // Right into the queue; left asks to delete the download.
                    SwipeRow(onQueue = { actions.addToQueue(item) }, onRemove = { removing = item }) {
                        ItemRow(
                            item,
                            playing = item.videoId == actions.playing,
                            // The page plays as a list, so it keeps playing
                            // offline: no radio that would need the network.
                            onClick = { actions.playList(list, i) },
                            onPlay = { actions.menu(item) },
                        )
                    }
                }
            }
        }
        removing?.let { item ->
            ConfirmDialog(
                title = "Remove download?",
                text = "${item.title} will no longer be saved on this phone.",
                confirm = "Remove",
                onDismiss = { removing = null },
                onConfirm = {
                    removing = null
                    item.videoId?.let { actions.removeDownloads(listOf(it)) }
                },
            )
        }
        StatusBar(listState.scrolledDown())
        Box(
            Modifier.statusBarsPadding().padding(8.dp).size(40.dp).clip(Tonearm.iconShape)
                .background(Color(0x9908080A)).clickable(onClick = onBack),
            contentAlignment = Alignment.Center,
        ) {
            Icon(Icons.back, role = IconRole.Nav)
        }
    }
}
