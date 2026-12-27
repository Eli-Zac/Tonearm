package app.tonearm

import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.core.CubicBezierEasing
import androidx.compose.animation.core.EaseOut
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.tween
import androidx.compose.animation.expandVertically
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.shrinkVertically
import androidx.compose.animation.slideInVertically
import androidx.compose.animation.slideOutVertically
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.interaction.DragInteraction
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material3.Text
import androidx.compose.runtime.*
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.BlurredEdgeTreatment
import androidx.compose.ui.draw.blur
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.graphics.BlendMode
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.CompositingStrategy
import androidx.compose.ui.graphics.TransformOrigin
import androidx.compose.ui.graphics.drawscope.clipRect
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.layout.onPlaced
import androidx.compose.ui.layout.positionInParent
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.TextUnit
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.media3.session.MediaController
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.drop
import kotlinx.coroutines.launch
import uniffi.tonearm_android.LyricLine
import uniffi.tonearm_android.Lyrics
import uniffi.tonearm_android.PartyRoomLine
import uniffi.tonearm_android.Syllable
import kotlin.math.pow

// The motion here is the desktop's (the lyrics panel in ui/app.slint):
// keep the two the same.

/** Where a song's lyrics stand. */
sealed interface LyricsState {
    data object Loading : LyricsState
    data object None : LyricsState
    data object Offline : LyricsState
    data class Found(val lyrics: Lyrics) : LyricsState
}

/** A row down the lyrics: a line, or the three dots of a long wait before
 *  the line `next`. */
private sealed interface LyricRow {
    /** The line number the ripple counts from. */
    val line: Int

    data class Line(val number: Int, val text: LyricLine) : LyricRow {
        override val line get() = number
    }

    data class Gap(val start: Long, val end: Long, val next: Int) : LyricRow {
        override val line get() = next - 1
    }
}

/** The rows as the shared core lays them out (the desktop's too): a long
 *  wait between lines gets the interlude dots. */
private fun rowsOf(lyrics: Lyrics): List<LyricRow> =
    lyrics.rows.mapNotNull { row: uniffi.tonearm_android.LyricRow ->
        val number = row.line.toInt()
        if (row.gap) {
            LyricRow.Gap(row.start.toLong(), row.end.toLong(), number)
        } else {
            lyrics.lines.getOrNull(number)?.let { LyricRow.Line(number, it) }
        }
    }

/** The line being sung at `t`: the last one started, or -1 before the
 *  first. A sung line stays lit through the quiet after it. */
private fun lineAt(lyrics: Lyrics, t: Long): Int {
    if (!lyrics.synced) return -1
    var found = -1
    for ((i, line) in lyrics.lines.withIndex()) {
        if (line.start.toLong() > t) break
        found = i
    }
    return found
}

/**
 * The time into the song, for every frame, from the core's own place (as
 * Tonearm Connect sends it), not Media3's clock, which can run a second
 * ahead. Small steps back as a reading lands are smoothed over; a seek
 * jumps.
 */
@Composable
fun rememberSongTime(controller: MediaController, playing: Boolean, song: String): LongState {
    val core = androidx.compose.ui.platform.LocalContext.current.tonearmCore
    val time = remember { mutableLongStateOf(core.positionNowMs().toLong()) }
    // A new song starts from the top. For a moment its readings can still
    // be the last song's place, so those are passed over until one from
    // near the start comes, or a couple of seconds go by (a song resumed
    // part way through).
    var fresh by remember { mutableStateOf<Pair<String, Long>?>(null) }
    var seen by remember { mutableStateOf(song) }
    if (seen != song) {
        seen = song
        fresh = song to System.nanoTime()
        time.longValue = 0
    }
    LaunchedEffect(controller, playing) {
        var raw = (core.positionNowMs().toLong() - CarLag.ms()).coerceAtLeast(0)
        var stamp = -1L
        while (true) {
            withFrameNanos { frame ->
                // In the car the sound arrives a little after the phone's position.
                var reading = (core.positionNowMs().toLong() - CarLag.ms()).coerceAtLeast(0)
                fresh?.let { (_, since) ->
                    val waited = (System.nanoTime() - since) / 1_000_000
                    if (reading < 1500 || waited > 2500) fresh = null else reading = 0
                }
                if (reading != raw || stamp < 0) {
                    raw = reading
                    stamp = frame
                }
                val ran = if (playing) ((frame - stamp) / 1_000_000).coerceAtMost(1500) else 0
                val guess = raw + ran
                val shown = time.longValue
                time.longValue = if (guess < shown && shown - guess < 400) shown else guess
            }
        }
    }
    return time
}

/**
 * The song's lyrics in place of its cover: the line being sung bright and
 * a little larger, a fifth of the way down, the rest faint and out of
 * focus by how far they are from it. Words fill syllable by syllable where
 * the source times them. Tap a line to play from it; scroll by hand and
 * the lyrics stay put for a few seconds. Hold a line, or press Share lyrics
 * from the corner, to share it: [onShare] gets the song's lines and that one's
 * place among them.
 */
@Composable
fun LyricsPane(
    state: LyricsState,
    controller: MediaController,
    time: LongState,
    onShare: (lines: List<String>, first: Int) -> Unit,
    modifier: Modifier = Modifier,
) {
    val lyrics = (state as? LyricsState.Found)?.lyrics
    val share = { line: Int ->
        val lines = lyrics?.lines.orEmpty().withIndex().filter { it.value.text.isNotBlank() }
        if (lines.isNotEmpty()) onShare(lines.map { it.value.text.trim() }, lines.indexOfLast { it.index <= line }.coerceAtLeast(0))
    }
    val room = rememberRoomLine()
    Box(modifier) {
        Column(Modifier.fillMaxSize()) {
            // Its room stays while a song nobody sings plays, so the lyrics never move.
            if (room != null) RoomLine(room, Modifier.fillMaxWidth().height(32.dp))
            LyricsViews(state, controller, time, share, Modifier.weight(1f).fillMaxWidth())
        }
        val shareSung = lyrics?.let { { share(if (it.synced) lineAt(it, time.longValue) else 0) } }
        val singing = rememberSinging(controller)
        if (singing.available) {
            SingingButton(singing, shareSung, Modifier.align(Alignment.BottomEnd))
        } else if (shareSung != null) {
            Box(
                Modifier.align(Alignment.BottomEnd).size(48.dp).clip(Tonearm.iconShape)
                    .clickable(onClick = shareSung)
                    .semantics { contentDescription = "Share lyrics" },
                contentAlignment = Alignment.Center,
            ) { Icon(Icons.shareNetwork, role = IconRole.Secondary, tone = IconTone.Idle) }
        }
    }
}

/** Who sings now and who is next, on one line. A name too long for it is cut
 *  short, into the room the other leaves, so both always show. */
@Composable
private fun RoomLine(line: PartyRoomLine, modifier: Modifier) {
    androidx.compose.ui.layout.Layout(
        {
            Title(line.now, size = 18.sp, weight = FontWeight.Bold)
            // Spaces that hold, as those at a text's end may not be measured.
            Title(line.between.replace(' ', '\u00A0'), size = 18.sp, weight = FontWeight.Bold)
            Title(line.next, size = 18.sp, weight = FontWeight.Bold)
        },
        modifier,
    ) { (now, between, next), constraints ->
        val loose = constraints.copy(minWidth = 0, minHeight = 0)
        val words = between.measure(loose)
        val room = (constraints.maxWidth - words.width).coerceAtLeast(0)
        val wanted = next.maxIntrinsicWidth(constraints.maxHeight)
        val first = now.measure(loose.copy(maxWidth = maxOf(room / 2, room - wanted)))
        val last = next.measure(loose.copy(maxWidth = (room - first.width).coerceAtLeast(0)))
        layout(constraints.maxWidth, constraints.maxHeight) {
            first.placeRelative(0, 0)
            words.placeRelative(first.width, 0)
            last.placeRelative(first.width + words.width, 0)
        }
    }
}

/** Whose turn it is to sing in a Party's Karaoke, or null outside it. The
 *  screen stays on meanwhile, to sing from. */
@Composable
private fun rememberRoomLine(): PartyRoomLine? {
    val core = androidx.compose.ui.platform.LocalContext.current.tonearmCore
    val view = androidx.compose.ui.platform.LocalView.current
    var line by remember { mutableStateOf(core.partyRoomLine()) }
    LaunchedEffect(core) {
        while (true) {
            delay(400)
            line = core.partyRoomLine()
        }
    }
    if (line != null) {
        DisposableEffect(view) {
            view.keepScreenOn = true
            onDispose { view.keepScreenOn = false }
        }
    }
    return line
}

@Composable
private fun LyricsViews(state: LyricsState, controller: MediaController, time: LongState, onHold: (Int) -> Unit, modifier: Modifier) {
    androidx.compose.animation.AnimatedContent(state, modifier, transitionSpec = { lyricsSwap() }, label = "lyrics") { shown ->
        val shownTime = heldWhileLeaving(time, transition.targetState == androidx.compose.animation.EnterExitState.PostExit)
        when (shown) {
            LyricsState.Loading -> LyricsSkeletonLines(Modifier.fillMaxSize())
            LyricsState.None -> Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
                Dim("No lyrics for this track", 16.sp)
            }
            LyricsState.Offline -> Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
                Dim("You're offline. Lyrics show once you're back online.", 16.sp, lines = 3, modifier = Modifier.padding(horizontal = 32.dp))
            }
            is LyricsState.Found ->
                if (shown.lyrics.synced) SyncedLyrics(shown.lyrics, controller, shownTime, onHold, Modifier.fillMaxSize())
                else PlainLyrics(shown.lyrics, onHold, Modifier.fillMaxSize())
        }
    }
}

/** The song's clock, standing still once `leaving`: lyrics fading out as
 *  the next song's come in stay where they were, rather than follow the
 *  new song's clock back to their top. */
@Composable
internal fun heldWhileLeaving(time: LongState, leaving: Boolean): LongState {
    val held = remember(time) { HeldTime(time) }
    SideEffect { held.leaving = leaving }
    return held
}

private class HeldTime(private val live: LongState) : LongState {
    var leaving by mutableStateOf(false)
    private var last = 0L
    override val longValue: Long
        get() = if (leaving) last else live.longValue.also { last = it }
}

/** One song's lyrics fade out, then the next's fade in. */
internal fun lyricsSwap(): androidx.compose.animation.ContentTransform {
    val half = 300
    return androidx.compose.animation.ContentTransform(
        targetContentEnter = androidx.compose.animation.fadeIn(tween(half, delayMillis = half)),
        initialContentExit = androidx.compose.animation.fadeOut(tween(half)),
        sizeTransform = null,
    )
}

/** While the lyrics are looked for: faint pulsing bars where the lines
 *  will be, starting where the sung line sits, the size of a line each. */
@Composable
private fun LyricsSkeletonLines(modifier: Modifier) {
    BoxWithConstraints(modifier.fadeEdges()) {
        Column(Modifier.fillMaxWidth().padding(top = maxHeight * 0.2f)) {
            listOf(0.82f, 0.64f, 0.9f, 0.56f, 0.74f, 0.86f, 0.5f, 0.7f).forEach { width ->
                Box(Modifier.padding(vertical = 9.dp + 4.dp)) {
                    TextSkeleton(width, 26.dp, SONG_SKELETON_WAIT)
                }
            }
        }
    }
}

@Composable
private fun PlainLyrics(lyrics: Lyrics, onHold: (Int) -> Unit, modifier: Modifier) {
    LazyColumn(modifier.fadeEdges(), contentPadding = PaddingValues(vertical = 24.dp)) {
        itemsIndexed(lyrics.lines) { i, line ->
            Text(
                line.text.ifBlank { " " },
                style = TextStyle(fontFamily = Tonearm.font, fontSize = 16.sp, lineHeight = 24.sp, color = Tonearm.text),
                modifier = Modifier.fillMaxWidth().tapOrHold({}) { onHold(i) },
            )
        }
        item { Credit(lyrics.source) }
    }
}

@Composable
private fun Credit(source: String) {
    Dim("Lyrics from $source", 12.sp, modifier = Modifier.padding(top = 28.dp))
}

/** One move of the lyrics to a new sung line. Every row starts `delta`
 *  pixels from where it now sits and rides back in, each on its own beat. */
private class Move(val delta: Float, val at: Long, val sung: Int)

/** Apple Music's ripple, as AMLL measures it, and the desktop draws it: a
 *  spring fitted by this curve over 800 ms. */
private val rippleEasing = CubicBezierEasing(0.228f, 0.481f, 0.069f, 1.05f)
private const val RIPPLE_MS = 800f

/** The line above the sung one moves first; each line under it 50 ms after
 *  the last, the step shrinking by 5% a line from the sung one down. Moving
 *  back up (a negative delta), it runs from the bottom, so no line overtakes
 *  the one it moves towards. */
private fun rippleDelay(rel: Int): Float =
    if (rel < 0) 0f else 50f + 1050f * (1f - (1f / 1.05f).pow(rel))

/** A frame clock for [moves], letting go of each once it has settled. */
@Composable
private fun rememberRippleClock(moves: MutableList<Move>): LongState {
    val clock = remember { mutableLongStateOf(0L) }
    LaunchedEffect(moves) {
        while (true) {
            withFrameNanos { frame ->
                clock.longValue = frame
                // The last row starts at most 1.15 s late.
                if (moves.isNotEmpty() && frame - moves.first().at > 2_100_000_000L) moves.removeAt(0)
            }
        }
    }
    return clock
}

/**
 * How far a row still sits from its place, from the moves under way. With
 * none it leaves the clock unread, or every row would work it out each frame.
 */
private fun shiftOf(line: Int, moves: List<Move>, clock: LongState): Float {
    if (moves.isEmpty()) return 0f
    val now = clock.longValue
    var shift = 0f
    for (move in moves) {
        val rel = if (move.delta < 0f) move.sung - line else line - move.sung
        val ms = (now - move.at) / 1_000_000f - rippleDelay(rel)
        val progress = (ms / RIPPLE_MS).coerceIn(0f, 1f)
        shift += move.delta * (1f - rippleEasing.transform(progress))
    }
    return shift
}

@Composable
private fun SyncedLyrics(lyrics: Lyrics, controller: MediaController, time: LongState, onHold: (Int) -> Unit, modifier: Modifier) {
    val rows = remember(lyrics) { rowsOf(lyrics) }
    val rowOfLine = remember(rows) {
        IntArray(lyrics.lines.size).also { index ->
            rows.forEachIndexed { i, row -> if (row is LyricRow.Line) index[row.number] = i }
        }
    }
    val sung by remember(lyrics) { derivedStateOf { lineAt(lyrics, time.longValue) } }
    // The interlude dots, while a long wait runs.
    val gap by remember(rows) {
        derivedStateOf {
            val t = time.longValue
            rows.indexOfFirst { it is LyricRow.Gap && t >= it.start && t < it.end }
        }
    }
    // The row brought into place: the dots in a wait, else the sung line.
    val target = when {
        gap >= 0 -> gap
        sung >= 0 -> rowOfLine[sung]
        else -> -1
    }

    // The moves still rippling, and their clock.
    val moves = remember(lyrics) { mutableStateListOf<Move>() }
    val clock = rememberRippleClock(moves)

    val list = rememberLazyListState()
    val scope = rememberCoroutineScope()
    // Scrolled by hand: the lyrics stop following the song for a while,
    // the lines stay sharp and evenly faint.
    var free by remember { mutableStateOf(false) }
    LaunchedEffect(list) {
        var settle: Job? = null
        list.interactionSource.interactions.collect { interaction ->
            when (interaction) {
                is DragInteraction.Start -> {
                    settle?.cancel()
                    moves.clear()
                    free = true
                }
                is DragInteraction.Stop, is DragInteraction.Cancel -> {
                    settle?.cancel()
                    settle = scope.launch {
                        delay(3000)
                        free = false
                    }
                }
            }
        }
    }

    // Felt: each line snapping into place, and each line passing the sung
    // line's place under a finger (and as a flick coasts on).
    val tick = rememberLyricTick()
    LaunchedEffect(list) {
        snapshotFlow { list.firstVisibleItemIndex }.drop(1).collect {
            if (free && list.isScrollInProgress) tick(true)
        }
    }

    BoxWithConstraints(modifier) {
        val top = maxHeight * 0.2f
        // The first placing jumps, so the lyrics open on the sung line.
        var placed by remember(lyrics) { mutableStateOf(false) }
        LaunchedEffect(target, free, lyrics) {
            if (free || target < 0) return@LaunchedEffect
            if (!placed) {
                moves.clear()
                list.scrollToItem(target)
                placed = true
                return@LaunchedEffect
            }
            // The list jumps to its new place at once, and every row starts
            // from where it was, so the move is drawn by the rows' ripple. A
            // line out of view starts a screen away, the way it lies.
            val now = list.layoutInfo.visibleItemsInfo.firstOrNull { it.index == target }
            val screen = list.layoutInfo.viewportSize.height.toFloat()
            val delta = now?.offset?.toFloat() ?: if (target < list.firstVisibleItemIndex) -screen else screen
            if (delta == 0f) return@LaunchedEffect
            tick(false)
            val line = rows[target].line
            Snapshot.withMutableSnapshot {
                moves.add(Move(delta, clock.longValue, if (rows[target] is LyricRow.Gap) line + 1 else line))
                list.requestScrollToItem(target)
            }
        }
        LazyColumn(
            Modifier.fillMaxSize().fadeEdges(),
            state = list,
            contentPadding = PaddingValues(top = top, bottom = maxHeight - top),
        ) {
            itemsIndexed(rows) { index, row ->
                val ripple = Modifier.graphicsLayer {
                    translationY = shiftOf(row.line, moves, clock)
                }
                when (row) {
                    is LyricRow.Gap -> Interlude(row, index == gap, time, ripple)
                    is LyricRow.Line -> Line(
                        row.text,
                        // A line whose last word is held past the next
                        // line's start stays lit until it ends, so that word
                        // fills to its end instead of jumping full as the
                        // focus moves on.
                        active = row.number == sung || run {
                            val line = row.text
                            val singing by remember(line) {
                                derivedStateOf {
                                    line.syllables.isNotEmpty() &&
                                        time.longValue >= line.start.toLong() && time.longValue < line.end.toLong()
                                }
                            }
                            lyrics.synced && singing
                        },
                        distance = kotlin.math.abs(row.number - sung.coerceAtLeast(0)),
                        free = free,
                        time = time,
                        modifier = ripple,
                        onHold = { onHold(row.number) },
                    ) { at ->
                        // A word tapped plays from that word, anywhere else
                        // on the line from the line's start.
                        controller.seekTo(at)
                        free = false
                    }
                }
            }
            item {
                Box(Modifier.graphicsLayer { translationY = shiftOf(lyrics.lines.size, moves, clock) }) {
                    Credit(lyrics.source)
                }
            }
        }
    }
}

/** Lyrics you can feel: a tick as each line snaps into place, and a lighter
 *  one for each line passing the sung line's place as you scroll them. This
 *  phone's own setting (Settings > Lyrics), off at first; never synced. */
object LyricHaptics {
    private const val PREFS = "lyrics"
    private const val KEY = "haptics"
    var on by mutableStateOf(false)
        private set
    private var loaded = false

    fun load(context: android.content.Context) {
        if (loaded) return
        loaded = true
        on = context.getSharedPreferences(PREFS, android.content.Context.MODE_PRIVATE).getBoolean(KEY, false)
    }

    fun set(context: android.content.Context, value: Boolean) {
        on = value
        context.getSharedPreferences(PREFS, android.content.Context.MODE_PRIVATE).edit().putBoolean(KEY, value).apply()
    }
}

/** A tick for a line snapping into place, when Settings say so. `light` for
 *  lines passing under a finger. */
@Composable
private fun rememberLyricTick(): (light: Boolean) -> Unit {
    val haptics = LocalHapticFeedback.current
    val context = LocalContext.current
    remember { LyricHaptics.load(context) }
    return remember(haptics) {
        { light ->
            if (LyricHaptics.on) {
                haptics.performHapticFeedback(if (light) HapticFeedbackType.SegmentFrequentTick else HapticFeedbackType.SegmentTick)
            }
        }
    }
}

private val lineFont = 26.sp
private const val GROW = 1.04f
private val growEasing = CubicBezierEasing(0.45f, 0f, 0.2f, 1f)

/** The desktop's two blur levels, light and heavy, as standard deviations
 *  of 1.2 and 3.2: as radii, with what's between drawn between. */
private fun blurOf(level: Float): Dp = when {
    level <= 0f -> 0.dp
    level <= 1f -> (1.2f * level).dp
    else -> (1.2f + 3.5f * (level - 1f).coerceAtMost(1f)).dp
}

@Composable
private fun Line(
    line: LyricLine,
    active: Boolean,
    distance: Int,
    free: Boolean,
    time: LongState,
    modifier: Modifier,
    onHold: () -> Unit,
    onTap: (Long) -> Unit,
) {
    // Lines fade with distance from the one being sung.
    val fade by animateFloatAsState(
        when {
            active -> 1f
            free -> 0.6f
            else -> (0.42f - 0.03f * distance).coerceIn(0.28f, 0.42f)
        },
        tween(350, easing = EaseOut),
    )
    // And go out of focus: 0 sharp, 1 a little, 2 a lot.
    val blur by animateFloatAsState(
        if (!free && distance > 1) minOf(2f, 0.6f * (distance - 1)) else 0f,
        tween(400, easing = EaseOut),
    )
    // The sung line grows.
    val grow by animateFloatAsState(if (active) GROW else 1f, tween(700, easing = growEasing))
    // Its words yet to be sung dim as the line brightens, on the same curve,
    // so the two together never dip darker than the line was.
    val unsung = animateFloatAsState(if (active) 0.4f else 1f, tween(350, easing = EaseOut))
    val align = line.align.toInt()
    val horizontal = when (align) {
        1 -> Alignment.End
        2 -> Alignment.CenterHorizontally
        else -> Alignment.Start
    }
    val origin = when (align) {
        1 -> TransformOrigin(1f, 0.5f)
        2 -> TransformOrigin(0.5f, 0.5f)
        else -> TransformOrigin(0f, 0.5f)
    }
    Column(
        modifier
            .fillMaxWidth()
            .tapOrHold({ onTap(line.start.toLong()) }, onHold)
            .padding(vertical = 9.dp),
        horizontalAlignment = horizontal,
    ) {
        // Laid out narrower by the growth, so the sung line, drawn larger,
        // still fits the width. As the desktop wraps for the grown size.
        Box(
            Modifier
                .fillMaxWidth(1f / GROW)
                .graphicsLayer {
                    alpha = fade
                    scaleX = grow
                    scaleY = grow
                    transformOrigin = origin
                }
                .blur(blurOf(blur), BlurredEdgeTreatment.Unbounded),
        ) {
            if (line.syllables.isNotEmpty()) {
                Words(line.syllables, align, lineFont, active, time, unsung, onHold, onTap)
            } else {
                Text(line.text, style = lyricStyle(lineFont, align), modifier = Modifier.fillMaxWidth())
            }
        }
        // Backing vocals come out from under their line while it is sung,
        // and tuck away after.
        if (line.background.isNotEmpty() || line.backgroundText.isNotBlank()) {
            val tenPx = with(LocalDensity.current) { 10.dp.roundToPx() }
            AnimatedVisibility(
                visible = active,
                enter = expandVertically(tween(300, easing = EaseOut)) +
                    fadeIn(tween(350, easing = EaseOut)) +
                    slideInVertically(tween(350, easing = EaseOut)) { -tenPx },
                exit = shrinkVertically(tween(300, easing = EaseOut)) +
                    fadeOut(tween(350, easing = EaseOut)) +
                    slideOutVertically(tween(350, easing = EaseOut)) { -tenPx },
            ) {
                Box(Modifier.padding(top = 4.dp).graphicsLayer { alpha = 0.85f }) {
                    if (line.background.isNotEmpty()) {
                        Words(line.background, align, lineFont * 0.6f, active, time, unsung, onHold, onTap)
                    } else {
                        Text(line.backgroundText, style = lyricStyle(lineFont * 0.6f, align), modifier = Modifier.fillMaxWidth())
                    }
                }
            }
        }
        if (line.translation.isNotBlank()) {
            Text(
                line.translation,
                style = lyricStyle(lineFont * 0.6f, align).copy(fontWeight = FontWeight.Medium),
                modifier = Modifier.fillMaxWidth().padding(top = 4.dp).graphicsLayer { alpha = fade * 0.7f },
            )
        }
    }
}

@Composable
private fun Modifier.tapOrHold(onTap: () -> Unit, onHold: () -> Unit) =
    combinedClickable(remember { MutableInteractionSource() }, indication = null, onLongClick = onHold, onClick = onTap)

private fun lyricStyle(size: TextUnit, align: Int, color: Color = Color.White) = TextStyle(
    fontFamily = Tonearm.font,
    fontWeight = FontWeight.Bold,
    fontSize = size,
    lineHeight = size * 1.3f,
    color = color,
    textAlign = when (align) {
        1 -> TextAlign.End
        2 -> TextAlign.Center
        else -> TextAlign.Start
    },
)

/** A line's syllables, grouped into words so a word never breaks across
 *  rows, each filling left to right as it is sung. */
/** How bright words yet to be sung are on a line that is always the sung
 *  one. */
private val FAINT: State<Float> = mutableFloatStateOf(0.4f)

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun Words(
    syllables: List<Syllable>,
    align: Int,
    size: TextUnit,
    active: Boolean,
    time: LongState,
    unsung: State<Float> = FAINT,
    onHold: () -> Unit = {},
    onWord: ((Long) -> Unit)? = null,
) {
    val words = remember(syllables) {
        val words = mutableListOf<MutableList<Syllable>>(mutableListOf())
        for (syllable in syllables) {
            words.last().add(syllable)
            if (syllable.text.endsWith(" ")) words.add(mutableListOf())
        }
        words.filter { it.isNotEmpty() }
    }
    val space = with(LocalDensity.current) { (size * 0.3f).toDp() }
    FlowRow(
        Modifier.fillMaxWidth(),
        horizontalArrangement = when (align) {
            1 -> Arrangement.spacedBy(space, Alignment.End)
            2 -> Arrangement.spacedBy(space, Alignment.CenterHorizontally)
            else -> Arrangement.spacedBy(space)
        },
    ) {
        for (word in words) {
            // A tap on a word plays from where it is sung.
            val tap = onWord?.let { seek ->
                Modifier.tapOrHold({ seek(word.first().start.toLong()) }, onHold)
            } ?: Modifier
            Row(tap) {
                for (syllable in word) SyllableText(syllable, size, active, time, unsung)
            }
        }
    }
}

/** How much of [SWELL] a letter the fill crosses at [at] has at [t]: it
 *  grows just ahead of the fill and settles slowly behind it, so the
 *  fullest letter is always the one being filled and the swell rolls
 *  along the line with it. */
private fun swell(t: Long, at: Long): Float {
    val k = if (t < at) 1 - (at - t) / SWELL_IN.toFloat() else 1 - (t - at) / SWELL_OUT.toFloat()
    return k.coerceIn(0f, 1f).let { it * it * (3 - 2 * it) }
}

/** A letter's growth at its fullest, and how long it grows ahead of the
 *  fill and settles behind it, in ms. */
private const val SWELL = 0.06f
private const val SWELL_IN = 180L
private const val SWELL_OUT = 650L

/** The letters of [text], each to swell on its own; one piece for a script
 *  whose letters join, which split apart would draw broken. */
private fun letters(text: String): List<String> {
    val joined = text.any {
        when (Character.UnicodeScript.of(it.code)) {
            Character.UnicodeScript.LATIN, Character.UnicodeScript.GREEK, Character.UnicodeScript.CYRILLIC,
            Character.UnicodeScript.HAN, Character.UnicodeScript.HIRAGANA, Character.UnicodeScript.KATAKANA,
            Character.UnicodeScript.HANGUL, Character.UnicodeScript.COMMON, Character.UnicodeScript.INHERITED -> false
            else -> true
        }
    }
    if (joined) return listOf(text)
    val breaks = java.text.BreakIterator.getCharacterInstance().apply { setText(text) }
    return generateSequence(breaks.first()) { breaks.next().takeIf { it != java.text.BreakIterator.DONE } }
        .zipWithNext { a, b -> text.substring(a, b) }
        .toList()
}

/** One syllable: faint until sung, then white from the left as far as the
 *  song has got through it, each letter swelling a touch as the fill
 *  crosses it ([swell]). Only the sung line's syllables fill; the rest are
 *  drawn whole. */
@Composable
private fun SyllableText(syllable: Syllable, fontSize: TextUnit, active: Boolean, time: LongState, unsung: State<Float>) {
    val start = syllable.start.toLong()
    val end = syllable.end.toLong()
    val text = syllable.text.trimEnd()
    // A line just left still settles its last letters.
    val moving by remember(syllable) { derivedStateOf { time.longValue > start - SWELL_IN && time.longValue < end + SWELL_OUT } }
    val style = lyricStyle(fontSize, 0)
    if (!active && !moving) {
        Text(text, style = style)
        return
    }
    // The fill crosses each letter in the time its width takes of the
    // syllable's.
    val measurer = rememberTextMeasurer()
    val pieces = remember(text) { letters(text) }
    val widths = remember(text, fontSize) { pieces.map { measurer.measure(it, style).size.width.toFloat() } }
    val total = widths.sum().coerceAtLeast(1f)
    Row {
        var before = 0f
        pieces.forEachIndexed { i, piece ->
            val from = start + ((end - start) * before / total).toLong()
            before += widths[i]
            val to = start + ((end - start) * before / total).toLong()
            Box(
                Modifier.graphicsLayer {
                    val grow = 1 + SWELL * swell(time.longValue, (from + to) / 2)
                    scaleX = grow
                    scaleY = grow
                    transformOrigin = TransformOrigin(0.5f, 0.65f)
                },
            ) {
                Text(piece, style = style, modifier = Modifier.graphicsLayer { if (active) alpha = unsung.value })
                if (active) Text(
                    piece,
                    style = style,
                    modifier = Modifier.drawWithContent {
                        val t = time.longValue
                        val progress = when {
                            t <= from -> 0f
                            t >= to -> 1f
                            else -> (t - from).toFloat() / (to - from).coerceAtLeast(1)
                        }
                        if (progress > 0f) clipRect(right = size.width * progress) { this@drawWithContent.drawContent() }
                    },
                )
            }
        }
    }
}

/** Three dots that fill one after another through a long wait between
 *  lines. They take no room until the wait begins. */
@Composable
private fun Interlude(gap: LyricRow.Gap, active: Boolean, time: LongState, modifier: Modifier) {
    AnimatedVisibility(
        visible = active,
        modifier = modifier,
        enter = expandVertically(tween(300, easing = EaseOut)) + fadeIn(tween(300, easing = EaseOut)),
        exit = shrinkVertically(tween(300, easing = EaseOut)) + fadeOut(tween(300, easing = EaseOut)),
    ) {
        Row(
            Modifier.padding(start = 2.dp, top = 9.dp, bottom = 9.dp).height(34.dp),
            horizontalArrangement = Arrangement.spacedBy(8.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            for (n in 0 until 3) {
                Box(
                    Modifier
                        .size(10.dp)
                        .graphicsLayer {
                            val progress = ((time.longValue - gap.start).toFloat() / (gap.end - gap.start).coerceAtLeast(1))
                                .coerceIn(0f, 1f)
                            alpha = 0.25f + 0.75f * (progress * 3 - n).coerceIn(0f, 1f)
                        }
                        .clip(CircleShape)
                        .background(Color.White),
                )
            }
        }
    }
}

/**
 * The lyrics in a small window under the cover, as on the desktop's Now
 * playing: every line, wrapped, scrolled so the line being sung sits at
 * the top, the lines under it fading out. The lines ripple up into place
 * and the sung one fills syllable by syllable, as in the full lyrics. Tap
 * it to open the lyrics.
 */
@Composable
fun LyricsPreview(lyrics: Lyrics, time: LongState, height: Dp, felt: Boolean, onOpen: () -> Unit, modifier: Modifier = Modifier) {
    // The line being sung, -1 before the first starts: none is lit then,
    // as on the desktop. The window still sits at the first.
    val singing by remember(lyrics) { derivedStateOf { lineAt(lyrics, time.longValue) } }
    val current by remember(lyrics) { derivedStateOf { singing.coerceAtLeast(0) } }
    val tops = remember(lyrics) { mutableStateMapOf<Int, Int>() }
    val heights = remember(lyrics) { mutableStateMapOf<Int, Int>() }
    // The same ripple as the full lyrics, as the window moves line to line.
    val moves = remember(lyrics) { mutableStateListOf<Move>() }
    val clock = rememberRippleClock(moves)
    var shown by remember(lyrics) { mutableIntStateOf(current) }
    // Felt as each line rides up, while the lines show (not under the
    // full lyrics, which have their own).
    val tick = rememberLyricTick()
    val feel by rememberUpdatedState(felt)
    LaunchedEffect(lyrics) {
        snapshotFlow { singing }.drop(1).collect { if (lyrics.synced && feel && it >= 0) tick(false) }
    }
    if (shown != current) {
        // The window jumps to the new line; the lines start from where
        // they were and ride up.
        val delta = ((tops[current] ?: 0) - (tops[shown] ?: 0)).toFloat()
        if (delta != 0f && kotlin.math.abs(current - shown) <= 3) moves.add(Move(delta, clock.longValue, current))
        else moves.clear()
        shown = current
    }
    val density = LocalDensity.current
    val fadeFrom = with(density) { (height - 20.dp).toPx() }
    val fadeOver = with(density) { 36.dp.toPx() }
    Box(
        modifier
            .fillMaxWidth()
            .height(height)
            .clipToBounds()
            // The line under the sung one fades into the cut, and a line
            // rippling down from above comes in soft.
            .fadeEdges(top = 0.05f, bottom = 0.55f)
            .clickable(interactionSource = remember { MutableInteractionSource() }, indication = null, onClick = onOpen),
    ) {
        Column(
            Modifier
                .fillMaxWidth()
                .wrapContentHeight(Alignment.Top, unbounded = true)
                .offset { IntOffset(0, -(tops[current] ?: 0)) },
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            lyrics.lines.forEachIndexed { i, line ->
                val sung = lyrics.synced && i == singing
                val lit = !lyrics.synced || sung
                val color by animateColorAsState(if (lit) Tonearm.text else Tonearm.text.copy(alpha = 0.5f), tween(300))
                Box(
                    Modifier
                        .fillMaxWidth()
                        .onPlaced {
                            tops[i] = it.positionInParent().y.toInt()
                            heights[i] = it.size.height
                        }
                        .graphicsLayer {
                            translationY = shiftOf(i, moves, clock)
                            // Lines fade out as they reach the bottom; the
                            // sung one stays whole.
                            val bottom = (tops[i] ?: 0) - (tops[current] ?: 0) + (heights[i] ?: 0)
                            alpha = if (i == current) 1f
                            else (1f - (bottom - fadeFrom) / fadeOver).coerceIn(0.15f, 1f)
                        },
                ) {
                    if (sung && line.syllables.isNotEmpty()) {
                        Words(line.syllables, 0, 18.sp, active = true, time = time)
                    } else {
                        Text(
                            line.text,
                            style = TextStyle(fontFamily = Tonearm.font, fontWeight = FontWeight.Bold, fontSize = 18.sp, lineHeight = 23.sp),
                            color = color,
                            modifier = Modifier.fillMaxWidth(),
                        )
                    }
                }
            }
        }
    }
}

/**
 * The line being sung along a fullscreen music video's foot: the Now
 * playing preview's lines and moves, centred, in a window one line tall.
 * The next line ripples up into place and the sung one fills syllable by
 * syllable, as under the cover. White whatever the theme: it sits on the
 * video, over a shade that keeps it readable.
 */
@Composable
fun VideoLyricLine(lyrics: Lyrics, time: LongState, size: TextUnit, modifier: Modifier = Modifier) {
    val singing by remember(lyrics) { derivedStateOf { lineAt(lyrics, time.longValue) } }
    val current by remember(lyrics) { derivedStateOf { singing.coerceAtLeast(0) } }
    val tops = remember(lyrics) { mutableStateMapOf<Int, Int>() }
    val heights = remember(lyrics) { mutableStateMapOf<Int, Int>() }
    val moves = remember(lyrics) { mutableStateListOf<Move>() }
    val clock = rememberRippleClock(moves)
    var shown by remember(lyrics) { mutableIntStateOf(current) }
    if (shown != current) {
        val delta = ((tops[current] ?: 0) - (tops[shown] ?: 0)).toFloat()
        if (delta != 0f && kotlin.math.abs(current - shown) <= 3) moves.add(Move(delta, clock.longValue, current))
        else moves.clear()
        shown = current
    }
    // As tall as the sung line, which a long one can wrap past.
    val window by androidx.compose.animation.core.animateDpAsState(
        with(LocalDensity.current) { (heights[current] ?: 0).toDp() },
        tween(300, easing = EaseOut),
        label = "window",
    )
    // Through a long wait between lines the line gives way to the three
    // dots, as in the full lyrics.
    val gaps = remember(lyrics) { rowsOf(lyrics).filterIsInstance<LyricRow.Gap>() }
    val gap by remember(lyrics) { derivedStateOf { gaps.firstOrNull { time.longValue >= it.start && time.longValue < it.end } } }
    val linesAlpha by animateFloatAsState(if (gap == null) 1f else 0f, tween(300), label = "linesAlpha")
    Box(modifier.fillMaxWidth().height(window).clipToBounds()) {
        gap?.let { wait ->
            Row(Modifier.align(Alignment.Center), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                for (n in 0 until 3) {
                    Box(
                        Modifier
                            .size(10.dp)
                            .graphicsLayer {
                                val progress = ((time.longValue - wait.start).toFloat() / (wait.end - wait.start).coerceAtLeast(1))
                                    .coerceIn(0f, 1f)
                                alpha = 0.25f + 0.75f * (progress * 3 - n).coerceIn(0f, 1f)
                            }
                            .clip(CircleShape)
                            .background(Color.White),
                    )
                }
            }
        }
        Column(
            Modifier
                .fillMaxWidth()
                .graphicsLayer { alpha = linesAlpha }
                .wrapContentHeight(Alignment.Top, unbounded = true)
                .offset { IntOffset(0, -(tops[current] ?: 0)) },
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            lyrics.lines.forEachIndexed { i, line ->
                val sung = i == singing
                val color by animateColorAsState(if (sung) Color.White else Color.White.copy(alpha = 0.5f), tween(300))
                Box(
                    Modifier
                        .fillMaxWidth()
                        .onPlaced {
                            tops[i] = it.positionInParent().y.toInt()
                            heights[i] = it.size.height
                        }
                        .graphicsLayer { translationY = shiftOf(i, moves, clock) },
                ) {
                    if (sung && line.syllables.isNotEmpty()) {
                        Words(line.syllables, 2, size, active = true, time = time)
                    } else {
                        Text(
                            line.text,
                            style = TextStyle(fontFamily = Tonearm.font, fontWeight = FontWeight.Bold, fontSize = size, textAlign = TextAlign.Center),
                            color = color,
                            modifier = Modifier.fillMaxWidth(),
                        )
                    }
                }
            }
        }
    }
}

/** Fades the content out at the top and bottom edges rather than cutting
 *  it off there: whole from `top` to `bottom`, as shares of the height. */
internal fun Modifier.fadeEdges(top: Float = 0.06f, bottom: Float = 0.88f) = this
    .graphicsLayer { compositingStrategy = CompositingStrategy.Offscreen }
    .drawWithContent {
        drawContent()
        drawRect(
            Brush.verticalGradient(
                0f to Color.Transparent,
                top to Color.Black,
                bottom to Color.Black,
                1f to Color.Transparent,
            ),
            blendMode = BlendMode.DstIn,
        )
    }
