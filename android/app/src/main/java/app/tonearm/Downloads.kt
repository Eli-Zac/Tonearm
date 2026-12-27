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
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Shape
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.withContext
import uniffi.tonearm_android.Item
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
    /** What those on their way wait for, "Waiting for Wi-Fi" say, or empty. */
    var waiting by mutableStateOf("")

    fun isSaved(id: String?) = id != null && id in saved

    /** What is on its way, or null with nothing to come. */
    fun coming(): String? = when {
        busy.isEmpty() -> null
        waiting.isNotEmpty() -> "$waiting • ${busy.size} to go"
        else -> "Downloading • ${busy.size} to go"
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
    val downloading by remember { derivedStateOf { state.busy.isNotEmpty() && state.waiting.isEmpty() } }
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

/**
 * A ring that fills clockwise as a song downloads, as the desktop's
 * `DownloadRing`: a faint track, the accent over the part done. `numbered`
 * puts the percentage in the middle, for a ring with room for it.
 */
@Composable
fun DownloadRing(progress: Float, size: Dp, stroke: Dp = 2.dp, numbered: Boolean = false) = Box(contentAlignment = Alignment.Center) {
    Canvas(Modifier.size(size)) {
        val width = stroke.toPx()
        val inset = width / 2
        val arc = Size(this.size.width - width, this.size.height - width)
        drawArc(Color(0x33FFFFFF), 0f, 360f, false, Offset(inset, inset), arc, style = Stroke(width))
        drawArc(
            Tonearm.accent, -90f, 360f * progress.coerceIn(0f, 1f), false, Offset(inset, inset), arc,
            style = Stroke(width, cap = StrokeCap.Round),
        )
    }
    if (numbered) {
        // Sized by the ring, not the system's text size, which would outgrow it.
        val text = with(androidx.compose.ui.platform.LocalDensity.current) { (size * 0.42f).toSp() }
        Odometer((progress * 100).toInt().coerceIn(0, 99).toFloat(), 0, Tonearm.text, text, FontWeight.Medium)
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
            busy != null -> DownloadRing(busy, 15.dp)
        }
    }
}

/**
 * A page's download button, in the row under its title beside the heart:
 * the plain icon to save every song, a ring of how many are saved while
 * they download, the filled accent icon once all are, as the desktop's
 * hero button.
 */
@Composable
fun HeaderDownload(songs: List<Item>, onDownload: () -> Unit) {
    val downloads = LocalDownloads.current
    val ids = remember(songs) { songs.mapNotNull { it.videoId } }
    if (ids.isEmpty()) return
    val all by remember(downloads, ids) { derivedStateOf { ids.all { it in downloads.saved } } }
    // How much is saved, or null with none on its way. Counts the songs on
    // their way as part done, so the ring moves while each one downloads,
    // not only as each lands.
    val done by remember(downloads, ids) {
        derivedStateOf {
            val (saved, busy) = downloads.saved to downloads.busy
            if (ids.none { it in busy }) null
            else ids.sumOf { if (it in saved) 1.0 else (busy[it] ?: 0f).toDouble() }.toFloat() / ids.size
        }
    }
    Box(
        Modifier.size(48.dp).clip(Tonearm.iconShape).clickable(onClick = onDownload),
        contentAlignment = Alignment.Center,
    ) {
        val far = done
        when {
            all -> Icon(Icons.download, role = IconRole.Page, filled = true, tone = IconTone.On)
            far != null -> DownloadRing(far, 24.dp, 2.5.dp, numbered = true)
            else -> Icon(Icons.download, role = IconRole.Page, tone = IconTone.Idle)
        }
    }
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
            coming ?: picks,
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
                list == null -> items(6) { RowSkeleton(it) }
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
