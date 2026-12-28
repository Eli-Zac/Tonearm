package app.tonearm

import androidx.compose.animation.core.CubicBezierEasing
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.snap
import androidx.compose.animation.core.tween
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.shape.CircleShape
import androidx.media3.session.MediaController
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.scrollBy
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Text
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.input.pointer.PointerEventPass
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import uniffi.tonearm_android.PartyAdder
import uniffi.tonearm_android.PartyAsk
import uniffi.tonearm_android.PartySongVotes
import uniffi.tonearm_android.QueuePart
import uniffi.tonearm_android.Song
import uniffi.tonearm_android.SongTempo
import uniffi.tonearm_android.Tonearm as Core
import kotlin.math.roundToInt

// The desktop's queue panel (QueueRow and the queue in ui/app.slint): the
// song playing, then what plays next, which can be dragged into a new
// order. Keep the two alike.

internal val queueRow @Composable get() = lineHeight(60)

/**
 * The queue as a full-screen sheet over Now playing, as Spotify's phone
 * queue: it rises from the queue button and goes with a swipe down or the
 * X. In a Party, the Party sits above the list as one button opening its
 * sheet; the list holds the song playing and what plays next. A slim player along
 * the bottom keeps play and pause at hand; tapping it goes back.
 */
@Composable
fun QueueSheet(
    core: Core,
    party: PartyUi,
    now: NowPlaying,
    controller: MediaController,
    onAsk: (PartyAsk?) -> Unit,
    onMenu: (Song, Int?) -> Unit,
    onRemove: (Int) -> Unit,
    onClose: () -> Unit,
) {
    // Now playing's own flowing backdrop under the queue, the same as on
    // Now playing, so the sheet reads as part of it. The cover is the
    // core's, as Now playing picks it.
    val playing = remember(now.id, now.queueVersion) { core.nowPlaying()?.takeIf { it.videoId == now.id } }
    val cover = playing?.cover?.ifEmpty { null } ?: ArtProvider.source(now.meta?.artworkUri)
    Box(Modifier.fillMaxSize().background(Tonearm.bg)) {
        FlowingBackdrop(cover, Modifier.fillMaxSize())
        QueueSheetBody(core, party, now, controller, onAsk, onMenu, onRemove, onClose)
    }
}

@Composable
private fun QueueSheetBody(
    core: Core,
    party: PartyUi,
    now: NowPlaying,
    controller: MediaController,
    onAsk: (PartyAsk?) -> Unit,
    onMenu: (Song, Int?) -> Unit,
    onRemove: (Int) -> Unit,
    onClose: () -> Unit,
) {
    Column(Modifier.fillMaxSize().systemBarsPadding()) {
        GrabBar(Modifier.align(Alignment.CenterHorizontally).padding(top = 8.dp))
        Row(Modifier.fillMaxWidth().height(52.dp).padding(start = 20.dp, end = 10.dp), verticalAlignment = Alignment.CenterVertically) {
            Title("Queue", size = 22.sp, weight = FontWeight.Bold, modifier = Modifier.weight(1f))
            // Not in a Party: the Party button opens Start or Join over the
            // queue. In one, the Party bar under the header opens its sheet.
            if (party.party == null) {
                Box(Modifier.size(44.dp).clip(Tonearm.iconShape).clickable { party.chooser = true }, contentAlignment = Alignment.Center) {
                    androidx.compose.foundation.Image(
                        androidx.compose.ui.res.painterResource(R.drawable.ic_button_party), "Party",
                        Modifier.size(22.dp), colorFilter = androidx.compose.ui.graphics.ColorFilter.tint(Tonearm.text),
                    )
                }
            }
            CloseButton(onClose)
        }
        // In a Party: the Party as one button, held above the list, opening
        // its sheet.
        PartyBar(party, Modifier.padding(start = 16.dp, end = 16.dp, bottom = 8.dp))
        QueuePane(core, party, onAsk, onMenu, onRemove, Modifier.weight(1f).fillMaxWidth())
        PlayerStrip(now, controller, onClose)
    }
}

/** The song playing, slim, along the sheet's foot: its cover, name and
 *  play or pause, with the progress line under, as the mini-player. */
@Composable
private fun PlayerStrip(now: NowPlaying, controller: MediaController, onOpen: () -> Unit) {
    Column(
        Modifier.padding(horizontal = 8.dp, vertical = 6.dp).fillMaxWidth()
            .clip(Tonearm.tileShape).background(Tonearm.island).clickable(onClick = onOpen),
    ) {
        Row(Modifier.padding(10.dp), verticalAlignment = Alignment.CenterVertically) {
            Art(ArtProvider.source(now.meta?.artworkUri), 44.dp)
            Column(Modifier.weight(1f).padding(horizontal = 12.dp)) {
                Title(now.meta?.title?.toString() ?: "", size = 15.sp)
                PlayerLine(now)
            }
            IconButton(if (now.playing) Icons.pause else Icons.play) {
                if (now.playing) controller.pause() else controller.play()
            }
        }
        ProgressLine(now)
    }
}

/** Items in the list before what is up next: "Now playing" and the song
 *  playing. */
private const val LEAD = 2

/** Each row's own side padding, the list running the screen's width for
 *  [SwipeRow]. */
private val SIDE = 16.dp

/** A row of what is up next: a part's heading, a song at its [place] in
 *  the queue, or the one standing for Tonearm DJ's picks. */
internal sealed interface UpNext {
    data class Heading(val text: String) : UpNext
    data class Track(val place: Int, val song: Song) : UpNext
    data object Dj : UpNext
}

/** What is to come after [index], each part under its heading. Another
 *  device's queue comes without [parts], and is all "Next up". */
internal fun upNextRows(songs: List<Song>, index: Int, parts: List<QueuePart>): List<UpNext> {
    val heads = parts.filter { it.start.toInt() > index }
        .ifEmpty { listOf(QueuePart("Next up", (index + 1).toUInt(), songs.size.toUInt())) }
    return heads.flatMap { part ->
        if (part.dj) return@flatMap listOf(UpNext.Heading(part.heading), UpNext.Dj)
        val places = part.start.toInt() until minOf(part.end.toInt(), songs.size)
        if (places.isEmpty()) emptyList()
        else listOf(UpNext.Heading(part.heading)) + places.map { UpNext.Track(it, songs[it]) }
    }
}

/** The parts once the song at [place] is taken out, before the core says. */
private fun List<QueuePart>.without(place: Int): List<QueuePart> = map { part ->
    fun shifted(at: UInt) = if (at.toInt() > place) at - 1u else at
    part.copy(start = shifted(part.start), end = shifted(part.end))
}

/**
 * The song playing, then the songs up next, all in one list.
 * Tap a song to play it, long press it for its menu. Drag one by its
 * handle to a new place: a raised copy follows the finger, the rows it
 * passes step aside to open the gap it will drop into, and near the top or
 * bottom the list scrolls on.
 */
@Composable
private fun QueuePane(
    core: Core,
    party: PartyUi,
    onAsk: (PartyAsk?) -> Unit,
    onMenu: (Song, Int?) -> Unit,
    onRemove: (Int) -> Unit,
    modifier: Modifier = Modifier,
) {
    val scope = rememberCoroutineScope()
    // Read at once, so the sheet opens on the queue as it is rather than
    // on "Play something" for a moment. Both are only locks in the core.
    var songs by remember { mutableStateOf(core.queue()) }
    var index by remember { mutableIntStateOf(core.playback().index.toInt()) }
    var parts by remember { mutableStateOf(core.queueParts()) }
    // Who added each song in a Party, by video id. Only songs somebody in
    // it chose are here, never ones the radio or autoplay put in.
    var adders by remember { mutableStateOf(core.partyAdders()) }
    remember { party.refresh(core) }
    LaunchedEffect(core) { party.follow(core) }
    // Each analysed song's tempo and key, by video id.
    var tempos by remember { mutableStateOf(emptyMap<String, SongTempo>()) }
    // A drag among the songs up next.
    val drag = remember { RowDrag() }
    // When a song was last tapped.
    var picked by remember { mutableLongStateOf(0L) }
    // A guest where the host or the mode only lets others add songs: the list is to look at.
    var locked by remember { mutableStateOf(core.party()?.let { !it.canReorder } ?: false) }
    // Not dragged while the votes order it, by the host either.
    var fixed by remember { mutableStateOf(core.party()?.let { !it.canDrag } ?: false) }
    // The votes, in a Party that has them.
    var votes by remember { mutableStateOf(core.partyVotes()) }
    fun vote(id: String, skip: Boolean) {
        scope.launch {
            votes = withContext(Dispatchers.IO) { core.partyVote(id, skip); core.partyVotes() }
        }
    }
    // Your own songs a Party that takes turns lets you swap, by place.
    var swaps by remember { mutableStateOf(core.partySwapButtons()) }
    // Only the Party's host takes songs out (or anyone, with no Party).
    var canRemove by remember { mutableStateOf(core.party()?.host ?: true) }
    var clears by remember { mutableStateOf(core.partyClears()) }
    var putBack by remember { mutableStateOf(core.canPutQueueBack()) }
    val list = rememberLazyListState()

    // The queue as the core has it, read again whenever it changes. Not
    // while a row is being dragged, which would pull the list from under it.
    LaunchedEffect(core) {
        // Read once more off the main thread, in case it moved meanwhile.
        var seen: ULong? = null
        var seenParty: ULong? = null
        var seenAnalysis: ULong? = null
        while (true) {
            if (!drag.active) {
                val read = withContext(Dispatchers.IO) {
                    val playback = core.playback()
                    val list = if (playback.version != seen) core.queue() to core.queueParts() else null
                    Triple(playback.version, playback.index.toInt(), list)
                }
                if (!drag.active) {
                    read.third?.let { songs = it.first; parts = it.second; seen = read.first }
                    index = read.second
                }
                putBack = withContext(Dispatchers.IO) { core.canPutQueueBack() }
                // Tempos follow the queue, and each analysis as it arrives.
                val analysed = core.analysisVersion()
                if (read.third != null || analysed != seenAnalysis) {
                    seenAnalysis = analysed
                    // Only songs without one yet, as the version moves with every analysis step.
                    val known = tempos
                    val ids = songs.map { it.videoId }.filter { it !in known }.distinct()
                    if (ids.isNotEmpty()) {
                        val found = withContext(Dispatchers.IO) { core.songTempos(ids) }
                        if (found.isNotEmpty()) tempos = known + found
                    }
                }
                // Adders follow both the queue and the Party.
                val party = withContext(Dispatchers.IO) { core.partyVersion() }
                if (read.third != null || party != seenParty) {
                    seenParty = party
                    val info = withContext(Dispatchers.IO) { core.party() }
                    locked = info?.let { !it.canReorder } ?: false
                    fixed = info?.let { !it.canDrag } ?: false
                    votes = withContext(Dispatchers.IO) { core.partyVotes() }
                    swaps = withContext(Dispatchers.IO) { core.partySwapButtons() }
                    canRemove = info?.host ?: true
                    clears = withContext(Dispatchers.IO) { core.partyClears() }
                    adders = withContext(Dispatchers.IO) { core.partyAdders() }
                }
            }
            delay(400)
        }
    }

    if (index !in songs.indices) {
        Box(modifier, contentAlignment = Alignment.Center) { Dim("Play something to start a queue", 15.sp) }
        return
    }
    // A heading takes a row's room, so a held song steps past it as it
    // steps past a song.
    val upNext = upNextRows(songs, index, parts)
    val rowPx = queueRow.let { with(LocalDensity.current) { it.toPx() } }

    Box(modifier) {
            LazyColumn(
                Modifier
                    .fillMaxSize()
                    // Only a song up next has a handle; the Party's buttons
                    // and the song playing are left alone.
                    .rowDrag(
                        drag,
                        list,
                        rowPx,
                        // Below the first heading, which would look like Now playing.
                        1..upNext.indexOfLast { it is UpNext.Track },
                        enabled = !fixed,
                        inset = SIDE,
                        // Headings stay put: only songs are picked up.
                        place = { info -> (info.index - LEAD).takeIf { upNext.getOrNull(it) is UpNext.Track } ?: -1 },
                    ) { a, b ->
                        // Dropped on a heading, it goes beside the song
                        // nearest it on the way.
                        val from = (upNext[a] as UpNext.Track).place
                        val to = (if (b > a) upNext.subList(a, b + 1).last { it is UpNext.Track }
                            else upNext.subList(b, a + 1).first { it is UpNext.Track }) as UpNext.Track
                        // The new order shows at once; the core catches up
                        // off the main thread.
                        val moved = songs.toMutableList()
                        moved.add(to.place, moved.removeAt(from))
                        songs = moved
                        scope.launch(Dispatchers.IO) { core.moveInQueue(from.toUInt(), to.place.toUInt()) }
                    },
                state = list,
                userScrollEnabled = !drag.active,
            ) {
                // LEAD counts these two.
                item(key = "now-label") {
                    // Room for a button, there or not, so the list stays where it is.
                    Row(Modifier.fillMaxWidth().padding(horizontal = SIDE).height(lineHeight(34)), verticalAlignment = Alignment.CenterVertically) {
                        SectionLabel("Now playing")
                        Spacer(Modifier.weight(1f))
                        votes?.takeIf { it.skip.isNotEmpty() }?.let { v ->
                            PillButton("Vote to skip • ${v.skip}", primary = v.skipMine, small = true, modifier = Modifier.padding(bottom = 4.dp)) { vote(songs[index].videoId, true) }
                        }
                        // Never in a Party, so never beside the vote.
                        if (putBack) {
                            PillButton("Restore queue", small = true, modifier = Modifier.padding(bottom = 4.dp)) {
                                putBack = false
                                scope.launch(Dispatchers.IO) { core.putQueueBack() }
                            }
                        }
                    }
                }
                item(key = "now") {
                    QueueRow(core, songs[index], tempos[songs[index].videoId], current = true, adder = adders[songs[index].videoId], modifier = Modifier.padding(horizontal = SIDE), onLongClick = { onMenu(songs[index], null) })
                }
                itemsIndexed(upNext) { i, row ->
                    if (row is UpNext.Heading) {
                        Row(Modifier.rowShift(drag, i, rowPx).fillMaxWidth().padding(horizontal = SIDE).height(queueRow), verticalAlignment = Alignment.Bottom) {
                            SectionLabel(row.text)
                            if (i == 0 && clears) {
                                Spacer(Modifier.weight(1f))
                                PillButton("Clear", small = true) {
                                    scope.launch { onAsk(withContext(Dispatchers.IO) { core.partyClear() }) }
                                }
                            }
                        }
                        return@itemsIndexed
                    }
                    if (row is UpNext.Dj) {
                        DjQueueRow(core, Modifier.rowShift(drag, i, rowPx).padding(horizontal = SIDE))
                        return@itemsIndexed
                    }
                    val (place, song) = row as UpNext.Track
                    val removable = canRemove || core.partyOwnSong(place.toUInt())
                    // Swiped right to left it goes: gone from the list at
                    // once, the core catching up off the main thread. A
                    // Party guest takes out only their own.
                    SwipeRow(
                        onQueue = null,
                        onRemove = if (!removable) null else {
                            {
                                songs = songs.toMutableList().also { if (place in it.indices) it.removeAt(place) }
                                parts = parts.without(place)
                                onRemove(place)
                            }
                        },
                    ) {
                        QueueRow(
                            core,
                            song,
                            tempos[song.videoId],
                            current = false,
                            handle = !fixed,
                            adder = adders[song.videoId],
                            votes = votes?.let { it.songs[song.videoId] ?: PartySongVotes(0u, false) },
                            onVote = { vote(song.videoId, false) },
                            onSwap = if (place.toUInt() !in swaps) null else ({ scope.launch { SwapSong.offer(core, song.videoId) } }),
                            // The row picked up leaves a gap; its raised copy
                            // is drawn over the list.
                            modifier = Modifier.rowShift(drag, i, rowPx).padding(horizontal = SIDE),
                            onClick = if (locked) null else {
                                {
                                    // The second tap of a double tap would
                                    // land on the song that slid under it.
                                    val now = android.os.SystemClock.uptimeMillis()
                                    if (now - picked > 500) scope.launch(Dispatchers.IO) { runCatching { core.skipTo(place.toUInt()) } }
                                    picked = now
                                }
                            },
                            onLongClick = { onMenu(song, if (removable) place else null) },
                        )
                    }
                }
            }
            // The raised copy, riding on the finger, kept within the view.
            (upNext.getOrNull(drag.from) as? UpNext.Track)?.song?.let { song ->
                QueueRow(
                    core,
                    song,
                    tempos[song.videoId],
                    current = false,
                    lifted = true,
                    handle = true,
                    adder = adders[song.videoId],
                    modifier = Modifier.liftedAt(drag, rowPx).padding(horizontal = SIDE),
                )
            }
    }
}

@Composable
private fun SectionLabel(text: String) {
    Text(
        text,
        style = TextStyle(fontFamily = Tonearm.font, fontWeight = FontWeight.Bold, fontSize = 16.sp, color = Tonearm.text),
        modifier = Modifier.padding(start = 4.dp, bottom = 4.dp).height(lineHeight(24)).wrapContentHeight(Alignment.CenterVertically),
    )
}

/** A waiting song's votes in a Party, and the press that gives or takes back
 *  this phone's. */
@Composable
private fun VoteButton(votes: PartySongVotes, onClick: () -> Unit) {
    Row(
        Modifier.padding(end = 10.dp).size(width = 52.dp, height = 36.dp).clip(Tonearm.iconShape)
            .background(Tonearm.hover).clickable(onClick = onClick),
        horizontalArrangement = Arrangement.spacedBy(4.dp, Alignment.CenterHorizontally),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Icon(Icons.arrowUp, role = IconRole.Small, tone = if (votes.mine) IconTone.On else IconTone.Idle)
        Text(
            "${votes.count}",
            color = if (votes.mine) Tonearm.accent else Tonearm.text,
            fontFamily = Tonearm.font, fontWeight = FontWeight.SemiBold, fontSize = 13.sp, maxLines = 1,
        )
    }
}

@Composable
private fun SwapButton(onClick: () -> Unit) {
    Box(
        Modifier.size(width = 40.dp, height = 44.dp).clip(Tonearm.iconShape)
            .clickable(onClickLabel = "Swap song", onClick = onClick).semantics { contentDescription = "Swap song" },
        contentAlignment = Alignment.Center,
    ) { Icon(Icons.swap, role = IconRole.Control, tone = IconTone.Idle) }
}

/** Tonearm DJ's picks: not shown, only that it is picking, and in what
 *  style. */
@Composable
internal fun DjQueueRow(core: Core, modifier: Modifier) {
    val row = remember { core.djRow() }
    ArtRow(
        row.title,
        row.line,
        art = { Art(row.cover, 48.dp, Tonearm.artShape(48.dp)) },
        modifier = modifier.height(queueRow).padding(start = 4.dp),
    ) {
        PillButton("Switch it up", small = true) { core.djSwitch() }
    }
}

/** A song in the queue: its art, title, artist and length, its key over its
 *  tempo once analysed, and a handle to drag it by. The song playing has its title in the accent colour. The row being
 *  dragged is raised above the rest. */
@Composable
internal fun QueueRow(
    core: Core,
    song: Song,
    tempo: SongTempo?,
    current: Boolean,
    lifted: Boolean = false,
    handle: Boolean = false,
    /** Who in the Party added it; null for the radio's and the phone's own. */
    adder: PartyAdder? = null,
    /** Its votes, in a Party that votes on what plays next. */
    votes: PartySongVotes? = null,
    onVote: () -> Unit = {},
    /** Swaps it for another: one of your own, in a Party that takes turns. */
    onSwap: (() -> Unit)? = null,
    modifier: Modifier = Modifier,
    onClick: (() -> Unit)? = null,
    onLongClick: (() -> Unit)? = null,
) {
    // A video shows its frame 16:9, as in search.
    val wide = song.isVideo || song.cover.contains("i.ytimg.com/vi")
    ArtRow(
        song.title,
        remember(song) { core.queueLine(song) },
        art = { PlayingArt(song.cover, 48.dp, Tonearm.artShape(48.dp), playing = current, width = if (wide) 85.dp else 48.dp) },
        modifier = modifier
            .height(queueRow)
            .raisedRow(lifted)
            .then(
                if (onClick != null || onLongClick != null) {
                    Modifier.combinedClickable(onClick = { onClick?.invoke() }, onLongClick = onLongClick)
                } else Modifier,
            )
            .padding(start = 4.dp),
        current = current,
    ) {
        if (tempo != null) {
            Column(
                Modifier.padding(start = 10.dp, end = if (handle && adder == null) 0.dp else 8.dp),
                horizontalAlignment = Alignment.End,
                verticalArrangement = Arrangement.spacedBy(2.dp),
            ) {
                if (tempo.key.isNotEmpty()) KeyChip(tempo.key, tempo.keyColor)
                if (tempo.bpm.isNotEmpty()) Dim("${tempo.bpm} BPM", 12.sp)
            }
        }
        // The room the tempo leaves after a long title.
        if (tempo == null && (votes != null || adder != null)) Spacer(Modifier.width(10.dp))
        if (votes != null) VoteButton(votes, onVote)
        if (onSwap != null) SwapButton(onSwap)
        // Who added it.
        if (adder != null) {
            Box(Modifier.padding(end = if (handle) 0.dp else 8.dp)) { PartyAvatar(adder.name, 22.dp, colour = Color(adder.colour.toInt())) }
        }
        if (handle) DragHandle()
    }
}
