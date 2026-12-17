package app.tonearm

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.ime
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.input.pointer.PointerEventPass
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.boundsInRoot
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalFocusManager
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import uniffi.tonearm_android.Item
import uniffi.tonearm_android.PlaylistFound
import uniffi.tonearm_android.SaveTarget
import uniffi.tonearm_android.Tonearm as Core

/** Liked Music's playlist id in the Add to playlist list. */
private const val LIKED = "LM"

/** The song Add to playlist is open for, from the player bar's plus or
 *  any song's menu; App shows the sheet while it is set. */
object SaveTo {
    var open by mutableStateOf<Item?>(null)
}

/**
 * A round save mark: a plus in an outline while [on] is false, a tick in a
 * filled accent circle once the song is saved. The player bar's Add to
 * playlist button, and each playlist's tick in its sheet ([plus] false
 * leaves the empty circle plain).
 */
@Composable
fun SaveCircle(on: Boolean, size: Dp, plus: Boolean = true, color: Color = Tonearm.text) {
    Canvas(Modifier.size(size)) {
        val stroke = size.toPx() * 0.075f
        val r = this.size.minDimension / 2f
        val c = Offset(r, r)
        if (on) {
            drawCircle(Tonearm.accent, r, c)
            val dark = Color(0xFF131316)
            drawLine(dark, Offset(r * 0.52f, r * 1.02f), Offset(r * 0.86f, r * 1.36f), stroke * 1.2f, StrokeCap.Round)
            drawLine(dark, Offset(r * 0.86f, r * 1.36f), Offset(r * 1.5f, r * 0.68f), stroke * 1.2f, StrokeCap.Round)
        } else {
            drawCircle(color, r - stroke / 2f, c, style = androidx.compose.ui.graphics.drawscope.Stroke(stroke))
            if (plus) {
                drawLine(color, Offset(r, r * 0.52f), Offset(r, r * 1.48f), stroke, StrokeCap.Round)
                drawLine(color, Offset(r * 0.52f, r), Offset(r * 1.48f, r), stroke, StrokeCap.Round)
            }
        }
    }
}

/**
 * Add to playlist for one song: find a playlist by name, make a new one,
 * or tick any number of them (Liked Music first) and save them all with
 * Done, as Spotify's sheet. Shown in the shared [Sheet].
 */
@Composable
fun SaveToSheet(
    item: Item,
    core: Core,
    onNew: () -> Unit,
    onToast: (String) -> Unit,
    onClose: () -> Unit,
) {
    val videoId = item.videoId.orEmpty()
    val scope = rememberCoroutineScope()
    val targets by produceState<List<SaveTarget>?>(null, videoId) {
        value = withContext(Dispatchers.IO) { runCatching { core.saveTargets(item) }.getOrNull() } ?: emptyList()
    }
    // What the song is in after this sheet, by playlist id.
    val on = remember(videoId) { mutableStateMapOf<String, Boolean>() }
    var query by remember(videoId) { mutableStateOf("") }
    // Spotify playlists found to have the song: each is read after the list
    // shows, and ticked as it turns out to.
    val found = remember(videoId) { mutableStateMapOf<String, Boolean>() }
    val tick = object : PlaylistFound {
        override fun found(playlistId: String) {
            scope.launch {
                found[playlistId] = true
                on.remove(playlistId)
            }
        }
    }
    LaunchedEffect(targets) {
        if (targets.orEmpty().none { it.spotify }) return@LaunchedEffect
        withContext(Dispatchers.IO) { core.spotifyPlaylistsWith(item, tick) }
    }
    // YouTube can't see a music-only track, so none ticked may only mean
    // that: the YouTube Music playlists are read for it too.
    LaunchedEffect(targets) {
        val list = targets ?: return@LaunchedEffect
        if (list.any { it.contains && it.id != LIKED && !it.spotify }) return@LaunchedEffect
        withContext(Dispatchers.IO) { core.youtubePlaylistsWith(item, list, tick) }
    }
    fun wasOn(t: SaveTarget) = if (t.id == LIKED) LikeState.of(videoId) ?: t.contains else t.contains || found[t.id] == true
    fun isOn(t: SaveTarget) = on[t.id] ?: wasOn(t)

    fun done() {
        val list = targets.orEmpty()
        val changed = list.filter { isOn(it) != wasOn(it) }
        onClose()
        if (changed.isEmpty()) return
        scope.launch {
            var added = 0
            var removed = 0
            var failure: String? = null
            withContext(Dispatchers.IO) {
                for (t in changed) {
                    val want = isOn(t)
                    runCatching {
                        if (t.id == LIKED) {
                            core.setLiked(videoId, want)
                            LikeState.note(videoId, want)
                        } else if (want) {
                            PlaylistAdds.added(t.id, item, core.addToPlaylist(t.id, item))
                        } else {
                            core.removeSongFromPlaylist(t.id, item)
                            PageCache.forgetPlaylist(t.id)
                        }
                    }.onSuccess { if (want) added++ else removed++ }
                        .onFailure { failure = it.message }
                }
            }
            val one = changed.singleOrNull()
            onToast(
                when {
                    failure != null && added + removed == 0 -> failure.orEmpty().ifEmpty { "Couldn't change the playlists" }
                    one != null && added == 1 -> "Added to ${one.title}"
                    one != null && removed == 1 -> "Removed from ${one.title}"
                    removed == 0 -> "Added to $added playlists"
                    added == 0 -> "Removed from $removed playlists"
                    else -> "Added to $added, removed from $removed"
                },
            )
        }
    }

    val focus = LocalFocusManager.current
    // The search box's place on screen: a touch anywhere else on the sheet
    // puts the keyboard away, and still does what it touched.
    var fieldBounds by remember { mutableStateOf(Rect.Zero) }
    var sheetBounds by remember { mutableStateOf(Rect.Zero) }
    // How far the keyboard is up, read each frame of its slide.
    val keyboard = with(LocalDensity.current) { WindowInsets.ime.getBottom(this).toDp() }
    Column(
        Modifier
            .fillMaxWidth()
            .clip(Tonearm.sheetShape)
            .background(Tonearm.raised)
            .navigationBarsPadding()
            // Above the keyboard while it is up, as the other sheets with a box.
            .imePadding()
            .onGloballyPositioned { sheetBounds = it.boundsInRoot() }
            .pointerInput(Unit) {
                awaitPointerEventScope {
                    while (true) {
                        val event = awaitPointerEvent(PointerEventPass.Initial)
                        val down = event.changes.firstOrNull { it.pressed && !it.previousPressed } ?: continue
                        val at = down.position + sheetBounds.topLeft
                        if (!fieldBounds.contains(at)) focus.clearFocus()
                    }
                }
            }
            .padding(top = 10.dp, bottom = 12.dp),
    ) {
        GrabBar(Modifier.align(Alignment.CenterHorizontally))
        Title("Add to playlist", size = 20.sp, weight = FontWeight.Bold, modifier = Modifier.padding(start = 20.dp, top = 14.dp, bottom = 12.dp))
        Box(Modifier.padding(horizontal = 20.dp).onGloballyPositioned { fieldBounds = it.boundsInRoot() }) {
            Field(query, { query = it }, "Find a playlist")
        }
        Spacer(Modifier.height(8.dp))
        // New playlist: names one, then the song goes in it.
        Row(
            Modifier.fillMaxWidth().padding(horizontal = 8.dp).clip(Tonearm.rowShape).clickable { onNew() }
                .heightIn(min = 56.dp).padding(horizontal = 12.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Box(Modifier.size(44.dp).clip(Tonearm.artShape(44.dp)).background(Color(0x14FFFFFF)), contentAlignment = Alignment.Center) {
                SaveCircle(false, 22.dp, color = Tonearm.dim)
            }
            Title("New playlist", size = 15.sp, modifier = Modifier.padding(start = 14.dp))
        }
        SheetLine(Modifier.padding(top = 4.dp))
        val list = targets
        // A fixed height, so the sheet doesn't grow as the list comes in;
        // shorter as the keyboard slides up, so the title and box stay in
        // sight, and longer again as it slides down, in step, with no jump.
        Box(Modifier.fillMaxWidth().height((360.dp - keyboard).coerceIn(200.dp, 360.dp))) {
            when {
                list == null -> Loading(Modifier.fillMaxSize())
                list.isEmpty() -> Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) { Dim("No playlists to add to", 15.sp) }
                else -> LazyColumn(Modifier.fillMaxSize()) {
                    val shown = list.filter { query.isBlank() || it.title.contains(query.trim(), ignoreCase = true) }
                    items(shown, key = { it.id }) { t ->
                        val ticked = isOn(t)
                        Row(
                            Modifier.fillMaxWidth().padding(horizontal = 8.dp).clip(Tonearm.rowShape)
                                .clickable { on[t.id] = !ticked }
                                .heightIn(min = 56.dp).padding(horizontal = 12.dp),
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            Art(t.art.ifEmpty { null }, 44.dp)
                            Column(Modifier.weight(1f).padding(start = 14.dp, end = 12.dp)) {
                                Title(t.title, size = 15.sp)
                                // Which service it is on, with its logo, as the desktop's.
                                Row(verticalAlignment = Alignment.CenterVertically) {
                                    androidx.compose.foundation.Image(
                                        androidx.compose.ui.res.painterResource(if (t.spotify) R.drawable.logo_spotify else R.drawable.logo_youtubemusic),
                                        null,
                                        Modifier.size(12.dp),
                                        colorFilter = androidx.compose.ui.graphics.ColorFilter.tint(if (t.spotify) Color(0xFF1DB954) else Color(0xFFFF0000)),
                                    )
                                    Dim(
                                        (if (t.spotify) "Spotify" else "YouTube Music") + if (t.line.isNotEmpty()) " · ${t.line}" else "",
                                        13.sp,
                                        modifier = Modifier.padding(start = 5.dp),
                                    )
                                }
                            }
                            SaveCircle(ticked, 24.dp, plus = false, color = Tonearm.dim)
                        }
                    }
                }
            }
        }
        SheetLine()
        Row(
            Modifier.fillMaxWidth().padding(start = 20.dp, end = 20.dp, top = 12.dp),
            horizontalArrangement = Arrangement.spacedBy(10.dp, Alignment.End),
        ) {
            PillButton("Cancel", onClick = onClose)
            PillButton("Done", primary = true, onClick = ::done)
        }
    }
}
