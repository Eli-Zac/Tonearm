package app.tonearm

import uniffi.tonearm_android.lyricsSearchAgain
import uniffi.tonearm_android.lyricsUnsure
import uniffi.tonearm_android.playStatusBusy
import uniffi.tonearm_android.playStatusParts
import uniffi.tonearm_android.playStatusSame
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.geometry.Offset
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.slideInVertically
import androidx.compose.animation.slideOutVertically
import androidx.compose.animation.core.Animatable
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.graphics.drawscope.clipRect
import androidx.compose.animation.core.FastOutSlowInEasing
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.infiniteRepeatable
import androidx.compose.animation.core.rememberInfiniteTransition
import androidx.compose.animation.core.tween
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.layout
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.LinkAnnotation
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextLinkStyles
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.style.TextOverflow
import uniffi.tonearm_android.Link
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.constrainWidth
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.media3.common.Player
import androidx.media3.session.MediaController
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import uniffi.tonearm_android.CastState
import uniffi.tonearm_android.DjState
import uniffi.tonearm_android.Item
import uniffi.tonearm_android.Tonearm as Core

/**
 * The song playing, full screen: its cover large over the same cover blown
 * up and blurred, as the desktop's player. The lyrics button swaps the
 * cover for the song's lyrics. Swipe down or press back to leave it.
 */
@Composable
fun NowPlayingScreen(
    now: NowPlaying,
    controller: MediaController,
    core: Core,
    panel: Panel,
    onPanel: (Panel) -> Unit,
    /** A song's menu, from a long press in the queue or the dots at the top. */
    onMenu: (Item) -> Unit,
    /** The Cast devices, and the button that opens the Devices sheet. */
    cast: CastState? = null,
    connect: uniffi.tonearm_android.ConnectView? = null,
    onCast: () -> Unit = {},
    /** Whether a sleep timer runs, and the button that opens its choices. */
    sleeping: Boolean = false,
    onSleep: () -> Unit = {},
    /** The queue button: the queue sheet. */
    onQueue: () -> Unit = {},
    /** Add to playlist, signed in; [saved] while the song is liked or in a playlist. */
    canSave: Boolean,
    saved: Boolean,
    onSave: () -> Unit,
    /** An artist's name tapped: their page. */
    onOpenArtist: (id: String, name: String) -> Unit,
    onFollow: (channelId: String, follow: Boolean, name: String) -> Unit,
    /** Swiped off the bottom: already gone, so no closing slide after. */
    onSwipedAway: () -> Unit = {},
    /** The back swipe that closes it. */
    back: BackSwipe,
    /** Whether it is meant to be showing: opened again, it comes back
     *  from wherever the last swipe left it. */
    open: Boolean = true,
    /** Whether it is still sliding up. */
    arriving: () -> Boolean = { false },
    /** A developer account's Auto mix just heard: its one-tap rating
     *  takes the panel buttons' row until answered. */
    rateMix: Boolean = false,
    onRated: () -> Unit = {},
    /** The queue's sheet, over all but the background, which they share. */
    queue: @Composable BoxScope.(SheetEdge) -> Unit = {},
    onClose: () -> Unit,
) {
    // A panel's button shows it, and pressed again goes back to the cover.
    val toggle = { p: Panel -> onPanel(if (panel == p) Panel.Cover else p) }
    // The song from the core's queue, by id: its cover and linked artists.
    // The session's details can still be the last song's for a moment, and
    // on a skip the session moves before the core does: looked up again as
    // the core's queue moves on, so the song is found once it has.
    val playing = remember(now.id, now.queueVersion) { core.nowPlaying()?.takeIf { it.videoId == now.id } }
    val cover = playing?.cover?.ifEmpty { null }?.let(::bigCover) ?: ArtProvider.source(now.meta?.artworkUri)
    // Each song's lyrics are looked for as it comes on, so they are ready
    // when the button is pressed. The core keeps those found.
    val title = now.meta?.title?.toString() ?: ""
    val artist = now.meta?.artist?.toString() ?: ""
    var shownLyricsFor by remember { mutableStateOf<String?>(null) }
    var lyricsPrefs by remember { mutableIntStateOf(-1) }
    // Looked up again when Settings change the translation. The lyrics'
    // own translation comes with them; Google Translate's for the rest of
    // the lines follows when it has come, as on the desktop.
    // Those the core has already are there from the first frame.
    fun known(id: String?) = id?.let { core.lyricsKnown(it) }?.let { LyricsState.Found(it) } ?: LyricsState.Loading
    val lyrics by produceState(remember { known(now.id) }, now.id, Prefs.version, Connection.online) {
        val id = now.id
        val shown = value
        // Only the connection changed: what is up stays, unless it was missing.
        if (shownLyricsFor == id && lyricsPrefs == Prefs.version && shown is LyricsState.Found) return@produceState
        lyricsPrefs = Prefs.version
        // Same song, a new translation: the lines stay up meanwhile.
        if (shown !is LyricsState.Found || shownLyricsFor != id) value = known(id)
        suspend fun search() = if (id == null) null else withContext(Dispatchers.IO) {
            runCatching { core.lyrics(id, title, artist, 0f) }.getOrNull()
        }
        var found = search()
        // A source that couldn't be reached may have them: asked again.
        for (wait in lyricsSearchAgain()) {
            if (found != null || id == null || !Connection.online || !lyricsUnsure(id)) break
            value = LyricsState.Failed
            delay(wait.toLong() * 1000)
            found = search()
        }
        shownLyricsFor = id
        value = found?.let { LyricsState.Found(it) } ?: when {
            !Connection.online -> LyricsState.Offline
            id != null && lyricsUnsure(id) -> LyricsState.Failed
            else -> LyricsState.None
        }
        if (found != null && id != null) {
            withContext(Dispatchers.IO) { runCatching { core.translatedLyrics(id) }.getOrNull() }
                ?.let { value = LyricsState.Found(it) }
        }
    }
    // The time into the song, every frame, for the lyrics.
    val time = rememberSongTime(controller, now.playing, now.id ?: "")
    // The song's bass hits, for the cover's pulse (Settings > Appearance),
    // looked for again until the song is analysed.
    val pulseOn = remember(Prefs.version) { core.coverPulse() }
    val bassHits by produceState(FloatArray(0), now.id, pulseOn) {
        value = FloatArray(0)
        val id = now.id ?: return@produceState
        while (pulseOn) {
            val found = withContext(Dispatchers.IO) { runCatching { uniffi.tonearm_android.bassHits(id) }.getOrNull() }
            if (!found.isNullOrEmpty()) {
                value = found.toFloatArray()
                break
            }
            delay(3000)
        }
    }
    // Handed to the fullscreen video, which shows the sung line.
    SideEffect {
        VideoScreen.lyrics = (lyrics as? LyricsState.Found)?.lyrics
        VideoScreen.time = time
    }
    val coverT by animateFloatAsState(if (panel == Panel.Cover) 1f else 0f, tween(220, easing = panelEasing))
    DragToClose(open, onClose = { onSwipedAway(); onClose() }, back) {
        PlayerPage(
            cover, open,
            scrolls = panel == Panel.Cover,
            bar = { onTop -> MiniPlayer(now, controller, cast, connect, onCast, saved = saved, onSave = onSave, onOpen = onTop) },
            under = {
                NowCards(
                    core, now, playing, onQueue, onOpenArtist, onFollow,
                    onMenu = { onMenu(it.asItem()) },
                    Modifier.graphicsLayer { alpha = coverT },
                    arriving,
                )
            },
            over = queue,
        ) {
            Row(Modifier.fillMaxWidth().height(56.dp), verticalAlignment = Alignment.CenterVertically) {
                Box(
                    Modifier.size(40.dp).clip(Tonearm.iconShape).clickable(onClick = onClose),
                    contentAlignment = Alignment.Center,
                ) { Icon(Icons.down, role = IconRole.Nav) }
                // Where the queue came from, as Spotify's top line: "PLAYING
                // FROM PLAYLIST" over its name. Read now and then, so a new
                // play shows its own while this is open. The row's height is
                // fixed, so the line changing moves nothing else.
                val from by produceState(remember { core.playingFrom() }, core, now.id, now.queueVersion) {
                    while (true) {
                        value = withContext(Dispatchers.IO) { runCatching { core.playingFrom() }.getOrNull() }
                        delay(1000)
                    }
                }
                Column(
                    Modifier.weight(1f).padding(horizontal = 8.dp),
                    horizontalAlignment = Alignment.CenterHorizontally,
                ) {
                    val shown = from
                    if (shown == null) {
                        Dim("Now playing", 13.sp)
                    } else {
                        Text(
                            shown.label, color = Tonearm.dim, fontFamily = Tonearm.font, fontSize = 10.sp,
                            letterSpacing = 1.sp, maxLines = 1, overflow = TextOverflow.Ellipsis,
                        )
                        Text(
                            shown.name, color = Tonearm.text, fontFamily = Tonearm.font, fontSize = 13.sp,
                            fontWeight = FontWeight.SemiBold, maxLines = 1, overflow = TextOverflow.Ellipsis,
                        )
                    }
                }
                // Opposite the arrow: on the cover, the song's menu, as a long
                // press in the queue opens it; with the lyrics or queue up, an
                // X that goes back to the cover. One fades into the other in
                // the same room, so the title never shifts.
                val showX by animateFloatAsState(if (panel != Panel.Cover) 1f else 0f, tween(220), label = "x")
                Box(
                    Modifier.size(40.dp).clip(Tonearm.iconShape).clickable {
                        if (panel != Panel.Cover) onPanel(Panel.Cover)
                        else playing?.let { onMenu(it.asItem()) }
                    },
                    contentAlignment = Alignment.Center,
                ) {
                    Box(Modifier.graphicsLayer { alpha = showX }) { CloseMark() }
                    Box(Modifier.graphicsLayer { alpha = 1f - showX }) {
                        Icon(Icons.dots, role = IconRole.Nav, filled = true)
                    }
                }
            }
            // The cover stays put under the lyrics and queue, only hidden,
            // so its moving cover keeps playing rather than loading again
            // each time it comes back.
            // Each view fades in and rises into place as the desktop's panel
            // views do: 220 ms, coming up 16 dp.
            val lyricsT by animateFloatAsState(if (panel == Panel.Lyrics) 1f else 0f, tween(220, easing = panelEasing))
            val rise = with(LocalDensity.current) { 16.dp.toPx() }
            Box(Modifier.weight(1f).fillMaxWidth()) {
                // The cover and the lyrics under it, centred in the room
                // left. The cover is as wide as everything else, and only
                // gives up size on a screen too short to fit it.
                // The playing song's music video, as Settings > Music videos
                // allow on this connection. None for a song.
                val context = androidx.compose.ui.platform.LocalContext.current
                var videoFailed by remember(now.id) { mutableStateOf(false) }
                var videoShown by remember(now.id) { mutableStateOf(false) }
                var videoLooked by remember(now.id) { mutableStateOf(false) }
                val video by produceState<uniffi.tonearm_android.VideoStream?>(null, now.id, Prefs.version) {
                    value = null
                    videoLooked = false
                    val id = now.id ?: return@produceState
                    val lookup = suspend {
                        kotlinx.coroutines.withContext(kotlinx.coroutines.Dispatchers.IO) {
                            if (!core.musicVideosNow(isMetered(context))) null
                            else runCatching { core.musicVideo(id) }.getOrNull()
                        }
                    }
                    value = lookup()
                    // Another device's video is told a few seconds after its
                    // song starts, when it has found the picture: look again.
                    var tries = 0
                    while (value == null && tries++ < 10) {
                        kotlinx.coroutines.delay(1000)
                        if (core.playingIsVideo()) value = lookup()
                    }
                    videoLooked = true
                }
                // A music video on its way: the cover takes its shape at once,
                // before the first frame, and goes back only if none comes.
                val videoComing = remember(now.id, Prefs.version) {
                    runCatching { core.playingIsVideo() && core.musicVideosNow(isMetered(context)) }.getOrDefault(false)
                }
                val showVideo = video?.takeIf { !videoFailed }
                SideEffect {
                    VideoScreen.pending = videoComing && !videoLooked && !videoFailed
                    VideoScreen.cover = cover
                    VideoScreen.open = true
                }
                DisposableEffect(Unit) {
                    onDispose {
                        VideoScreen.pending = false
                        VideoScreen.open = false
                    }
                }
                // A mix into a video keeps the square until it ends, for
                // the pair of covers it shows.
                var mixing by remember { mutableStateOf(false) }
                val wide = !mixing && !videoFailed && ((videoComing && !(videoLooked && video == null)) || (showVideo != null && videoShown))
                val wideT by animateFloatAsState(
                    if (wide) 1f else 0f,
                    tween(450, easing = FastOutSlowInEasing),
                    label = "video shape",
                )
                BoxWithConstraints(
                    Modifier.fillMaxSize().graphicsLayer { alpha = coverT; translationY = (1f - coverT) * rise },
                ) {
                    // The cover's square: as wide as everything else, and
                    // smaller only on a screen too short to fit it with the
                    // lyrics under it.
                    val side = minOf(maxWidth, maxHeight - 80.dp).coerceAtLeast(0.dp)
                    // A music video keeps its own shape (16:9): the cover gives
                    // up height from the bottom, its top and width where they
                    // were, and the lyrics under it take the room.
                    val coverHeight = side - side * (7f / 16f) * wideT
                    val lyricsHeight = 60.dp + (side - coverHeight)
                    Column(
                        Modifier.fillMaxSize(),
                        verticalArrangement = Arrangement.Center,
                        horizontalAlignment = Alignment.CenterHorizontally,
                    ) {
                        // Slides as songs change, swipes to skip, and plays the
                        // album's moving cover, or the music video, when it has one.
                        CoverCarousel(
                            now.id?.let { CoverSong(it, cover) },
                            now.index,
                            now.queueVersion,
                            core,
                            controller,
                            Modifier.width(side).height(coverHeight).graphicsLayer {
                                // Read each frame here alone, so only the layer redraws.
                                val grow = 1f + 0.035f * bassPulse(bassHits, time.longValue / 1000f)
                                scaleX = grow
                                scaleY = grow
                            },
                            video = showVideo,
                            onVideoFailed = { videoFailed = true },
                            onVideoShown = { videoShown = true },
                            onMixing = { mixing = it },
                            canSkip = now.canMove,
                        )
                        // A few lines from where the song is, under the cover,
                        // as on the desktop. Tap them for the lyrics.
                        // The room is kept from the start, while they load and
                        // when there are none, so the cover never shifts.
                        Spacer(Modifier.height(20.dp))
                        LyricsSwap(lyrics, time, cover, font = 18.sp, gap = 8.dp, lines = 2, Modifier.fillMaxWidth().height(lyricsHeight)) { found, shownTime, arrival ->
                            LyricsPreview(found, shownTime, arrival, height = lyricsHeight, felt = panel == Panel.Cover, onOpen = { onPanel(Panel.Lyrics) })
                        }
                    }
                }
            // Over the hidden cover: taking every touch, so a swipe
            // there never skips the song.
                if (panel != Panel.Cover) {
                    Box(Modifier.fillMaxSize().pointerInput(Unit) { awaitPointerEventScope { while (true) awaitPointerEvent() } })
                }
                // Kept while fading out, so they leave as smoothly as they came.
                if (lyricsT > 0f) {
                    LyricsPane(
                        lyrics, cover, controller, time,
                        onShare = { lines, first ->
                            LyricsShare.open = LyricsToShare(playing?.title ?: title, playing?.artist ?: artist, cover, lines, first)
                        },
                        Modifier.fillMaxSize().graphicsLayer {
                            alpha = lyricsT
                            translationY = (1f - lyricsT) * rise
                        },
                    )
                }
            }
            Spacer(Modifier.height(10.dp))
            // The name, with Add to playlist beside it as on the desktop: a
            // tick once the song is liked or in a playlist.
            Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                Column(Modifier.weight(1f)) {
                    // From the core's queue, known the moment the song
                    // changes, and kept through loading and seeking. A bar
                    // stands in only while neither knows it yet.
                    val songTitle = playing?.title ?: now.meta?.title?.toString().orEmpty()
                    val songArtist = playing?.artist ?: now.meta?.artist?.toString().orEmpty()
                    // Each line keeps one height, loaded or not, so nothing
                    // above or below moves when it fills in.
                    // One line, scrolling when too long, as the desktop's.
                    Box(Modifier.fillMaxWidth().height(lineHeight(30)), contentAlignment = Alignment.CenterStart) {
                        if (songTitle.isEmpty()) {
                            TextSkeleton(width = 0.6f, height = 24.dp, appearAfterMs = SONG_SKELETON_WAIT)
                        } else {
                            Marquee(
                                songTitle,
                                TextStyle(
                                    color = Tonearm.text, fontFamily = Tonearm.font,
                                    fontWeight = FontWeight.Bold, fontSize = 24.sp, lineHeight = 30.sp,
                                ),
                            )
                        }
                    }
                    Spacer(Modifier.height(4.dp))
                    Box(Modifier.fillMaxWidth().height(lineHeight(24)), contentAlignment = Alignment.CenterStart) {
                        // A Party's song can come with no artist: nothing to wait for.
                        if (songArtist.isEmpty() && now.party.isEmpty()) {
                            TextSkeleton(width = 0.35f, height = 18.dp, appearAfterMs = SONG_SKELETON_WAIT)
                        } else {
                            ArtistLine(playing?.artists.orEmpty(), songArtist, onOpenArtist)
                        }
                    }
                }
                // Its room is kept signed out too, so the title never wraps differently.
                Box(Modifier.padding(start = 12.dp).size(48.dp)) {
                    if (canSave) SaveButton(saved, onSave)
                }
            }
            // A guest's "In Eli's Party", in the room that is always kept
            // here, so nothing moves on joining or leaving. Otherwise how
            // often the user has played the song, from Last.fm, faded in once
            // it has said.
            var plays by remember { mutableStateOf(core.lastfmPlays()) }
            LaunchedEffect(core, now.id, now.queueVersion) {
                while (true) {
                    plays = withContext(Dispatchers.IO) { runCatching { core.lastfmPlays() }.getOrDefault(-1L) }
                    delay(1000)
                }
            }
            Row(Modifier.fillMaxWidth().height(lineHeight(22)), verticalAlignment = Alignment.CenterVertically) {
                Box(Modifier.weight(1f), contentAlignment = Alignment.CenterStart) {
                    if (now.party.isNotEmpty()) {
                        // The device a remote controls, with the count after it.
                        Row(verticalAlignment = Alignment.CenterVertically) {
                            Title(now.party, size = 13.sp, color = Tonearm.accent, modifier = Modifier.weight(1f, fill = false))
                            if (plays > 0) Dim(" • " + if (plays == 1L) "1 scrobble" else "$plays scrobbles", 13.sp)
                        }
                    } else {
                        var lastPlays by remember { mutableStateOf(0L) }
                        if (plays >= 0) lastPlays = plays
                        androidx.compose.animation.AnimatedVisibility(
                            plays >= 0,
                            enter = androidx.compose.animation.fadeIn(tween(400)),
                            exit = androidx.compose.animation.fadeOut(tween(250)),
                        ) {
                            Dim(
                                when (lastPlays) {
                                    0L -> "No scrobbles on Last.fm yet"
                                    1L -> "1 scrobble on Last.fm"
                                    else -> "$lastPlays scrobbles on Last.fm"
                                },
                                13.sp,
                            )
                        }
                    }
                }
                TempoKey(rememberTempo(core, now.id, atOnce = true))
            }
            SeekBar(now, controller)
            Spacer(Modifier.height(10.dp))
            Controls(now, controller, core)
            Spacer(Modifier.height(8.dp))
            // The panels: lyrics on the left, the queue on the right. Lit
            // while shown; lyrics dim when the song has none. A mix's rating
            // takes the same 48 dp, so nothing above or below moves.
            // The two fade into each other, in the same 48 dp.
            androidx.compose.animation.Crossfade(rateMix, animationSpec = tween(250), label = "rate") { rating ->
            if (rating) {
                Box(Modifier.fillMaxWidth().height(48.dp), contentAlignment = Alignment.Center) {
                    RateMixStrip(core, onRated)
                }
            } else Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                PanelButton(
                    Icons.lyrics,
                    when {
                        panel == Panel.Lyrics -> IconTone.On
                        lyrics == LyricsState.None -> IconTone.Off
                        else -> IconTone.Idle
                    },
                ) { toggle(Panel.Lyrics) }
                Spacer(Modifier.weight(1f))
                // The sleep timer: lit, with a dot, while one runs, as the desktop's.
                Box(
                    Modifier.size(48.dp).clip(Tonearm.iconShape).clickable(onClick = onSleep),
                    contentAlignment = Alignment.Center,
                ) {
                    Icon(Icons.moon, role = IconRole.Secondary, tone = if (sleeping) IconTone.On else IconTone.Idle)
                    if (sleeping) {
                        Box(
                            Modifier.align(Alignment.BottomCenter).padding(bottom = 4.dp).size(5.dp)
                                .clip(CircleShape).background(Tonearm.accent),
                        )
                    }
                }
                Spacer(Modifier.weight(1f))
                // Lit while the music plays on a device, or is reaching one.
                Box(
                    Modifier.size(48.dp).clip(Tonearm.iconShape).clickable(onClick = onCast)
                        .semantics { contentDescription = "Devices" },
                    contentAlignment = Alignment.Center,
                ) {
                    val away = !connect?.remote.isNullOrEmpty() || (cast != null && (cast.active >= 0 || cast.connecting))
                    DeviceIcon(DeviceKind.playing(cast, connect, rememberOutputDevice()), if (away) IconTone.On else IconTone.Idle, IconRole.Secondary)
                }
                Spacer(Modifier.weight(1f))
                // The queue rises over all of this as its own sheet.
                PanelButton(Icons.queue, IconTone.Idle, onQueue)
            }
            }
            Spacer(Modifier.height(12.dp))
        }
    }
}

/**
 * The [player] fills the screen down to the system's own bar. The page
 * scrolls up to what is [under] it, whose top shows behind that bar, or in
 * [PEEK] on a phone with none. A bar of buttons is too tall for that: the
 * page ends above it, so nothing shows behind the buttons. Scrolled past the player's own buttons, the
 * [bar] stands in for them at the top; it is given what goes back up.
 * A sheet [over] it all has no ground of its own: the page ends at the
 * sheet's edge, and the one background goes on behind both.
 */
@Composable
private fun PlayerPage(
    cover: String?,
    open: Boolean,
    scrolls: Boolean,
    bar: @Composable (onTop: () -> Unit) -> Unit,
    under: @Composable () -> Unit,
    over: @Composable BoxScope.(SheetEdge) -> Unit,
    player: @Composable ColumnScope.() -> Unit,
) {
    val scroll = rememberScrollState()
    LaunchedEffect(open) { if (open) scroll.scrollTo(0) }
    LaunchedEffect(scrolls) { if (!scrolls) scroll.animateScrollTo(0) }
    val scope = rememberCoroutineScope()
    val bars = WindowInsets.systemBars
    val sides = Modifier.windowInsetsPadding(bars.only(WindowInsetsSides.Horizontal)).padding(horizontal = 24.dp)
    BoxWithConstraints(Modifier.fillMaxSize().background(Tonearm.bg)) {
        // No height for a gesture bar, which takes no taps.
        val buttons = WindowInsets.tappableElement.only(WindowInsetsSides.Bottom)
        val buttonsHeight = buttons.asPaddingValues().calculateBottomPadding()
        val page = maxHeight - maxOf(bars.asPaddingValues().calculateBottomPadding(), buttonsHeight + PEEK)
        // Sideways there is no room for it all: the page scrolls, lyrics too.
        val low = page < 440.dp
        val tall = maxOf(page, if (low) 520.dp else 0.dp)
        val end = if (buttonsHeight > 0.dp) {
            Modifier.windowInsetsPadding(buttons).fadeEdges(top = 0f, bottom = 1f - PEEK / 2 / (maxHeight - buttonsHeight))
        } else {
            Modifier
        }
        // The desktop's expanded Now playing background, flowing.
        FlowingBackdrop(cover, Modifier.fillMaxSize())
        val edge = remember { SheetEdge() }
        Box(Modifier.fillMaxSize().drawWithContent { clipRect(bottom = edge.top().coerceIn(0f, size.height)) { this@drawWithContent.drawContent() } }) {
            Column(Modifier.fillMaxSize().then(end).verticalScroll(scroll, enabled = scrolls || low)) {
                Column(
                    Modifier.fillMaxWidth().height(tall).windowInsetsPadding(bars.only(WindowInsetsSides.Top)).then(sides),
                    horizontalAlignment = Alignment.CenterHorizontally,
                    content = player,
                )
                Box(sides.windowInsetsPadding(bars.only(WindowInsetsSides.Bottom)).padding(bottom = 24.dp)) { under() }
            }
            val past = with(LocalDensity.current) { (tall - BUTTONS_FOOT).roundToPx() }
            val pinned by remember(past) { derivedStateOf { scroll.value > past } }
            AnimatedVisibility(
                pinned,
                enter = slideInVertically(tween(220, easing = panelEasing)) { -it },
                exit = slideOutVertically(tween(220, easing = panelEasing)) { -it },
            ) {
                // The cards pass under it, dimmed out before the status bar.
                Box(
                    Modifier.background(Brush.verticalGradient(0.6f to Tonearm.bg, 1f to Color.Transparent))
                        .windowInsetsPadding(bars.only(WindowInsetsSides.Top)).then(sides).padding(top = 6.dp, bottom = 16.dp),
                ) { bar { scope.launch { scroll.animateScrollTo(0) } } }
            }
        }
        over(edge)
    }
}

private val PEEK = 14.dp

/** How far above the player's foot its play button stands. */
private val BUTTONS_FOOT = 160.dp

/** The song's tempo and key, once known, across from its scrobbles. */
@Composable
private fun TempoKey(tempo: uniffi.tonearm_android.SongTempo?) {
    // Kept while it fades out.
    var shown by remember { mutableStateOf(tempo) }
    if (tempo != null) shown = tempo
    androidx.compose.animation.AnimatedVisibility(
        tempo != null,
        enter = androidx.compose.animation.fadeIn(tween(400)),
        exit = androidx.compose.animation.fadeOut(tween(250)),
    ) {
        Row(Modifier.padding(start = 8.dp), verticalAlignment = Alignment.CenterVertically) {
            shown?.let {
                if (it.bpm.isNotEmpty()) Dim("${it.bpm} BPM", 13.sp, figures = true)
                if (it.key.isNotEmpty()) {
                    Spacer(Modifier.width(8.dp))
                    KeyChip(it.key, it.keyColor)
                }
            }
        }
    }
}

/** How long a song's skeletons wait before showing, in milliseconds. A song
 *  skipped to usually has its details and lyrics at once, from the cache;
 *  a bone that came up for those few frames would only flicker. */
internal const val SONG_SKELETON_WAIT = 300

/** How hard the bass hits at `t` seconds, 0 to 1, from `bassHits`' pairs of
 *  time and strength: full on a hit, falling away over a tenth of a second
 *  or so, as the desktop's (core `analysis::bass_pulse`). */
private fun bassPulse(hits: FloatArray, t: Float): Float {
    var lo = 0
    var hi = hits.size / 2
    while (lo < hi) {
        val mid = (lo + hi) / 2
        if (hits[mid * 2] <= t) lo = mid + 1 else hi = mid
    }
    if (lo == 0) return 0f
    val at = hits[(lo - 1) * 2]
    return hits[(lo - 1) * 2 + 1] * kotlin.math.exp(-(t - at) / 0.09f)
}

/** The app's one X, drawn by every close button through `CloseButton`. */
@Composable
internal fun CloseMark(tone: IconTone = IconTone.Strong) {
    Icon(Icons.close, tone = tone)
}

/** The app's one close button: `CloseMark` in a round 44 dp tap target.
 *  `tone` is the X's, idle where the close is secondary to a card. */
@Composable
internal fun CloseButton(onClick: () -> Unit, modifier: Modifier = Modifier, tone: IconTone = IconTone.Strong) {
    Box(modifier.size(44.dp).clip(Tonearm.iconShape).clickable(onClick = onClick), contentAlignment = Alignment.Center) {
        CloseMark(tone)
    }
}

/** A bone, `width` of the room across, where text will be. */
@Composable
internal fun TextSkeleton(width: Float, height: androidx.compose.ui.unit.Dp, appearAfterMs: Int = 0) {
    Bone(Modifier.fillMaxWidth(width).height(height), appearAfterMs = appearAfterMs)
}

/** The song's artists as [words] has them, each name opening their page where
 *  YouTube Music links one, as the desktop's artist line does. The links come
 *  a moment after the words on a skip, and change nothing about their look. */
@Composable
private fun ArtistLine(artists: List<Link>, words: String, onOpen: (String, String) -> Unit) {
    val style = TextStyle(fontFamily = Tonearm.font, fontWeight = FontWeight.Medium, fontSize = 17.sp, color = Tonearm.dim)
    val text = buildAnnotatedString {
        append(words)
        var from = 0
        for (artist in artists) {
            val at = words.indexOf(artist.name, from)
            if (at < 0) continue
            from = at + artist.name.length
            val id = artist.id ?: continue
            // Looks just like the rest of the line: no colour, no underline.
            val plain = TextLinkStyles(SpanStyle(color = Tonearm.dim, textDecoration = TextDecoration.None))
            addLink(LinkAnnotation.Clickable(id, plain) { onOpen(id, artist.name) }, at, from)
        }
    }
    Text(text, style = style, maxLines = 1, overflow = TextOverflow.Ellipsis)
}

/** What Now Playing shows above the song's name. The queue is a sheet of
 *  its own over the whole screen (QueueSheet). */
enum class Panel { Cover, Lyrics }

/** The desktop's panel views' curve, cubic-bezier(0.22, 1, 0.36, 1). */
internal val panelEasing = androidx.compose.animation.core.CubicBezierEasing(0.22f, 1f, 0.36f, 1f)

@Composable
private fun PanelButton(glyph: String, tone: IconTone, onClick: () -> Unit) {
    Box(
        Modifier.size(48.dp).clip(Tonearm.iconShape).clickable(onClick = onClick),
        contentAlignment = Alignment.Center,
    ) { Icon(glyph, role = IconRole.Secondary, tone = tone) }
}

/** The playing song's bar, with the times under it. */
@Composable
fun SeekBar(now: NowPlaying, controller: MediaController) {
    var dragging by remember { mutableStateOf<Float?>(null) }
    val duration = now.duration.coerceAtLeast(0)
    // Where a tap or drag sent the song. The position read back lags the
    // audio by up to a second, so the bar holds here until it catches up
    // rather than jumping back to where it was.
    var seekedTo by remember { mutableStateOf<Long?>(null) }
    val target = seekedTo
    if (target != null && kotlin.math.abs(now.position - target) < 1500) {
        SideEffect { seekedTo = null }
    }
    LaunchedEffect(target) {
        if (target != null) {
            delay(2000)
            seekedTo = null
        }
    }
    fun seek(ms: Long) {
        seekedTo = ms
        controller.seekTo(ms)
    }
    val position = target ?: now.position
    val raw = if (duration > 0) position.toFloat() / duration else 0f
    // A jump the listener didn't make, as a preview starting just before
    // its mix or the next song taking over, glides there: the fill shows
    // the place plus what is left of the gap, easing away over 450 ms while
    // the song goes on. A tap or drag goes straight where it was put.
    val gap = remember { androidx.compose.animation.core.Animatable(0f) }
    val glideScope = rememberCoroutineScope()
    var lastRaw by remember { mutableFloatStateOf(raw) }
    SideEffect {
        if (raw != lastRaw) {
            val jump = kotlin.math.abs(raw - lastRaw) > 0.03f && target == null && dragging == null
            val from = lastRaw + gap.value
            lastRaw = raw
            glideScope.launch {
                if (jump) {
                    gap.snapTo(from - raw)
                    gap.animateTo(0f, tween(450, easing = androidx.compose.animation.core.CubicBezierEasing(0.2f, 0f, 0f, 1f)))
                } else if (target != null || dragging != null) {
                    gap.snapTo(0f)
                }
            }
        }
    }
    val shown = dragging ?: (raw + if (target == null) gap.value else 0f).coerceIn(0f, 1f)
    // The song's audio on its way. Only once it has taken a moment: a song
    // found at once shouldn't flash.
    var waiting by remember { mutableStateOf(false) }
    LaunchedEffect(now.loading) {
        if (now.loading) delay(LOADING_AFTER_MS)
        waiting = now.loading
    }
    // Where the mix into the next song starts and ends, from the core once
    // it has planned it, as shares of the bar; null for none.
    val core = androidx.compose.ui.platform.LocalContext.current.tonearmCore
    // Read again at once when the song changes, and kept with the song it
    // was read for, so the last song's times never land on the new one.
    var spanOf by remember { mutableStateOf<Pair<String?, List<Long>>>(now.id to core.mixSpanMs()) }
    LaunchedEffect(core, now.id) {
        val id = now.id
        while (true) {
            spanOf = id to withContext(Dispatchers.IO) { runCatching { core.mixSpanMs() }.getOrDefault(emptyList()) }
            delay(500)
        }
    }
    val spanMs = spanOf.second.takeIf { spanOf.first == now.id }.orEmpty()
    // The playhead eats into a mix still coming in.
    val mark = if (spanMs.size == 2 && duration > 0) {
        val to = (spanMs[1].toFloat() / duration).coerceIn(0f, 1f)
        (spanMs[0].toFloat() / duration).coerceIn(minOf(shown, to), to) to to
    } else null
    val status = playStatusLines()
    val shine = statusShine(playStatusBusy(status.line) || playStatusBusy(status.details.orEmpty()))
    Column(Modifier.fillMaxWidth()) {
        SeekTrack(
            shown,
            fixed = !now.canMove,
            loading = waiting && dragging == null,
            marks = { thick -> MixMarks(now.id, mark, thick) },
            onDrag = { dragging = it },
            onSeek = { if (duration > 0) seek((it * duration).toLong()) },
        )
        Box(Modifier.fillMaxWidth()) {
            val at = dragging?.let { (it * duration).toLong() } ?: position
            Dim(clock(at), 12.sp, modifier = Modifier.align(Alignment.CenterStart), figures = true)
            StatusWords(status.line, Modifier.align(Alignment.Center).padding(horizontal = lineHeight(40)).shone(shine, 0), status.heard)
            Dim(if (duration > 0) clock(duration) else "", 12.sp, modifier = Modifier.align(Alignment.CenterEnd), figures = true)
        }
        // What the Status line page adds about where the song comes from. Its
        // room is there for as long as any of them is on.
        status.details?.let {
            Box(Modifier.fillMaxWidth().height(18.dp), contentAlignment = Alignment.Center) { StatusWords(it, Modifier.shone(shine, 1)) }
        }
    }
}

/**
 * The mix bands of [song], crossfading rather than sliding when the band
 * starts somewhere else: when the next song takes over the bar mid mix,
 * the old song's band fades out where it stood at the end while the new
 * song's, what is left of the mix at its start, fades in, the playhead
 * eating into it; and when that has run out, it fades over to the mix out
 * of the new song near its end, rather than racing across the bar.
 */
@Composable
private fun MixMarks(song: String?, span: Pair<Float, Float>?, thick: () -> Dp) {
    // Each band's place, latched, so one fading out stays where it was.
    val spans = remember { mutableStateMapOf<Pair<String?, Int>, Pair<Float, Float>>() }
    var turn by remember { mutableIntStateOf(0) }
    var lastSong by remember { mutableStateOf(song) }
    var lastFrom by remember { mutableStateOf<Float?>(null) }
    if (song != lastSong) {
        lastSong = song
        lastFrom = null
    }
    if (span != null) {
        val before = lastFrom
        if (before != null && kotlin.math.abs(span.first - before) > 0.25f) turn++
        lastFrom = span.first
    }
    val key = song to turn
    if (span != null) spans[key] = span
    SideEffect {
        if (spans.size > 4) spans.keys.filter { it != key }.take(spans.size - 2).forEach { spans.remove(it) }
    }
    androidx.compose.animation.Crossfade(key, animationSpec = tween(500), label = "mix marks") { shownKey ->
        MixMark(if (shownKey == key) span else spans[shownKey], thick)
    }
}

/**
 * The mix into the next song, as the computer shows it: a band of white
 * light standing on the seek bar over the stretch the two songs overlap,
 * soft at both ends like the loading sweep, with a faint glow round it.
 * Never narrower than 20 dp, so a short mix still shows. It comes in gently
 * once the mix is planned and glides if the plan moves. [span] is the start
 * and end as shares of the bar, null for none, and [thick] the bar's height.
 */
@Composable
private fun MixMark(span: Pair<Float, Float>?, thick: () -> Dp) {
    val shown by androidx.compose.animation.core.animateFloatAsState(if (span != null) 1f else 0f, tween(500), label = "mix mark")
    // Starts where it first shows, never sliding in from the left; moves
    // steadily between reads, every half second, as the playhead eats it.
    var latched by remember { mutableStateOf<Pair<Float, Float>?>(null) }
    if (span != null) latched = span
    val last = latched ?: return
    val glide = tween<Float>(500, easing = androidx.compose.animation.core.LinearEasing)
    val from by androidx.compose.animation.core.animateFloatAsState(last.first, glide, label = "mix mark from")
    val to by androidx.compose.animation.core.animateFloatAsState(last.second, glide, label = "mix mark to")
    if (shown <= 0f) return
    androidx.compose.foundation.Canvas(Modifier.fillMaxWidth().height(28.dp)) {
        val least = 20.dp.toPx()
        val a = from * size.width
        val b = maxOf(to, from) * size.width
        val span = maxOf(b - a, least).coerceAtMost(size.width)
        val left = ((a + b - span) / 2).coerceIn(0f, size.width - span)
        val y = size.height / 2
        fun band(alpha: Float) = Brush.horizontalGradient(
            0f to Color.Transparent,
            0.3f to Color.White.copy(alpha = alpha * shown),
            0.7f to Color.White.copy(alpha = alpha * shown),
            1f to Color.Transparent,
            startX = left,
            endX = left + span,
        )
        // The glow round it.
        val glow = 12.dp.toPx()
        drawRoundRect(
            band(0.19f),
            topLeft = androidx.compose.ui.geometry.Offset(left, y - glow / 2),
            size = androidx.compose.ui.geometry.Size(span, glow),
            cornerRadius = androidx.compose.ui.geometry.CornerRadius(glow / 2),
        )
        // The band itself, on the track.
        val h = thick().toPx()
        drawRoundRect(
            band(1f),
            topLeft = androidx.compose.ui.geometry.Offset(left, y - h / 2),
            size = androidx.compose.ui.geometry.Size(span, h),
            cornerRadius = androidx.compose.ui.geometry.CornerRadius(h / 2),
        )
    }
}

/** The lines under the seek bar: what the player is doing, from the core
 *  (Buffering, Mixing, Analysing, or the quality it streams at), with a
 *  mix's tempo and key, and the Status line page's line, null with them off. */
private data class StatusLines(
    val line: String = "",
    val details: String? = null,
    val heard: uniffi.tonearm_android.SongTempo? = null,
)

/** Both lines, read together so they change together. */
@Composable
private fun playStatusLines(): StatusLines {
    val core = androidx.compose.ui.platform.LocalContext.current.tonearmCore
    // Read at once, so the second line's room is there from the first frame
    // and nothing above moves; what is under way waits to show, as below.
    var lines by remember {
        fun settled(line: String) = line.takeUnless(::playStatusBusy).orEmpty()
        mutableStateOf(StatusLines(settled(core.playStatus()), core.playStatusDetails()?.let(::settled)))
    }
    LaunchedEffect(core) {
        var last = lines
        var since = 0L
        while (true) {
            val now = withContext(Dispatchers.IO) {
                val line = runCatching { core.playStatus() }.getOrDefault("")
                val mixing = line == "Mixing"
                // A moment with no reading keeps the last.
                val heard = if (mixing) runCatching { core.mixHeard() }.getOrNull() ?: last.heard else null
                StatusLines(line, runCatching { core.playStatusDetails() }.getOrNull(), heard)
            }
            val at = android.os.SystemClock.uptimeMillis()
            if (!playStatusSame(now.line, last.line) || !playStatusSame(now.details.orEmpty(), last.details.orEmpty())) since = at
            // Held a moment before it shows, so a song found at once doesn't
            // flash Buffering, nor a quick analysis Analysing.
            if (at - since >= STATUS_HOLD_MS) lines = now
            last = now
            delay(
                when {
                    // Each percent as it counts up.
                    now.details?.let(::playStatusBusy) == true -> 40
                    now.heard != null -> 100
                    else -> 250
                },
            )
        }
    }
    return lines
}

/** What stands in one place on a status line. */
private sealed interface StatusPlace {
    /** A song downloaded by hand gets a mark rather than the word, so its
     *  quality fits between the times. */
    data object Mark : StatusPlace

    /** With the tempo and key a mix has now after them, or null. */
    data class Words(val words: String, val heard: Tempo?) : StatusPlace

    /** Whether only numbers differ, which turn where they are. */
    fun turnsInto(next: StatusPlace?) = when (this) {
        is Words -> next is Words && playStatusSame(words, next.words) && (heard == null) == (next.heard == null)
        Mark -> next == Mark
    }
}

private data class Tempo(val bpm: Float, val key: String)

/** A line's places: the mark, then its words; null for none. */
private fun statusPlaces(line: String, heard: uniffi.tonearm_android.SongTempo?): List<StatusPlace?> {
    val tempo = heard?.bpm?.toFloatOrNull()?.takeIf { line == "Mixing" }?.let { Tempo(it, heard.key) }
    val downloaded = line.startsWith("Downloaded")
    val rest = if (downloaded) line.removePrefix("Downloaded").removePrefix(" • ") else line
    val words = (if (tempo != null) "$rest:" else rest).split(" • ", limit = STATUS_WORDS).filter { it.isNotEmpty() }
    return listOf(StatusPlace.Mark.takeIf { downloaded }) +
        List(STATUS_WORDS) { i -> words.getOrNull(i)?.let { StatusPlace.Words(it, tempo) } }
}

/** A status line, each thing on it changing on its own: what goes fades out
 *  where it is, then the rest closes up as what is new comes in. */
@Composable
private fun StatusWords(line: String, modifier: Modifier = Modifier, heard: uniffi.tonearm_android.SongTempo? = null) {
    val wanted by rememberUpdatedState(statusPlaces(line, heard))
    // Each place, and how many times what stands there has been replaced.
    var shown by remember { mutableStateOf(wanted.map { it to 0 }) }
    var leaving by remember { mutableStateOf(emptySet<Int>()) }
    LaunchedEffect(Unit) {
        snapshotFlow { wanted }.collect { next ->
            val stays = shown.zip(next) { (was, _), place -> if (was == null) place == null else was.turnsInto(place) }
            leaving = shown.indices.filter { shown[it].first != null && !stays[it] }.toSet()
            if (leaving.isNotEmpty()) delay(STATUS_OUT_MS.toLong())
            shown = next.mapIndexed { i, place -> place to shown[i].second + if (stays[i]) 0 else 1 }
            leaving = emptySet()
        }
    }
    Row(verticalAlignment = Alignment.CenterVertically, modifier = modifier) {
        shown.forEachIndexed { i, (place, turn) ->
            StatusSlot(turn, leaving = i in leaving) {
                when (place) {
                    null -> {}
                    StatusPlace.Mark -> {
                        Icon(Icons.download, role = IconRole.Mark, tone = IconTone.Idle, filled = true)
                        Spacer(Modifier.width(5.dp))
                    }
                    is StatusPlace.Words -> {
                        // The mark is the first place, the first words the second.
                        if (i > 1) Bullet(12.sp)
                        for (part in remember(place.words) { playStatusParts(place.words) }) {
                            if (part.text.isNotEmpty()) StatusText(part.text)
                            part.percent?.let { Odometer(it.toFloat(), 0, Tonearm.dim, 12.sp, FontWeight.Medium) }
                        }
                        place.heard?.let { MixHeard(it.bpm, it.key) }
                    }
                }
            }
        }
    }
}

/** The band of light running across both lines while either is busy, at one
 *  place on the two: 0 to 1 across the wider, and a little past. */
private class StatusShine(val sweep: State<Float>) {
    val widths = FloatArray(2)
}

@Composable
private fun statusShine(busy: Boolean): StatusShine? {
    if (!busy) return null
    val sweep = rememberInfiniteTransition(label = "status shine")
        .animateFloat(-0.4f, 1.4f, infiniteRepeatable(tween(1400, easing = androidx.compose.animation.core.LinearEasing)), label = "shine")
    return remember(sweep) { StatusShine(sweep) }
}

/** [shine] on the words of line [row] of the two, which share a centre. */
private fun Modifier.shone(shine: StatusShine?, row: Int) = if (shine == null) this else this
    // Drawn on its own, so the light lands on the words only.
    .graphicsLayer { compositingStrategy = androidx.compose.ui.graphics.CompositingStrategy.Offscreen }
    .drawWithContent {
        drawContent()
        shine.widths[row] = size.width
        val across = shine.widths.max()
        val band = across * 0.35f
        val x = size.width / 2 + (shine.sweep.value - 0.5f) * across
        drawRect(
            Brush.horizontalGradient(
                0f to Color.Transparent,
                0.5f to Color.White,
                1f to Color.Transparent,
                startX = x - band,
                endX = x + band,
            ),
            blendMode = androidx.compose.ui.graphics.BlendMode.SrcAtop,
        )
    }

/** Room for one place on a status line. What the line began with is just
 *  there; each new [turn] after, it goes from the
 *  room the last one had to its own, its words cut at its edge, so none
 *  are ever drawn over their neighbour's. */
@Composable
private fun StatusSlot(turn: Int, leaving: Boolean, content: @Composable RowScope.() -> Unit) {
    val width = remember { intArrayOf(0) }
    val from = remember(turn) { width[0] }
    val room = remember(turn) { Animatable(if (turn == 0) 1f else 0f) }
    val alpha = remember(turn) { Animatable(if (turn == 0) 1f else 0f) }
    LaunchedEffect(room) { room.animateTo(1f, tween(320, easing = panelEasing)) }
    LaunchedEffect(alpha, leaving) { alpha.animateTo(if (leaving) 0f else 1f, tween(STATUS_OUT_MS)) }
    Row(
        verticalAlignment = Alignment.CenterVertically,
        modifier = Modifier
            .clipToBounds()
            .layout { measurable, constraints ->
                val words = measurable.measure(constraints)
                width[0] = constraints.constrainWidth(androidx.compose.ui.util.lerp(from, words.width, room.value))
                layout(width[0], words.height) { words.place(0, 0) }
            }
            .graphicsLayer { this.alpha = alpha.value },
        content = content,
    )
}

@Composable
private fun StatusText(text: String) {
    Text(
        text,
        color = Tonearm.dim,
        fontFamily = Tonearm.font,
        fontSize = 12.sp,
        fontWeight = FontWeight.Medium,
        maxLines = 1,
        overflow = TextOverflow.Ellipsis,
        figures = true,
    )
}

/** The tempo and key heard as a mix moves them, after Mixing, each digit
 *  rolling to the next. */
@Composable
private fun MixHeard(tempo: Float, key: String) {
    Spacer(Modifier.width(3.dp))
    Odometer(tempo, 1, Tonearm.dim, 12.sp, FontWeight.Medium)
    StatusText(" BPM")
    if (key.isNotEmpty()) {
        Spacer(Modifier.width(3.dp))
        RollingText(key, Tonearm.dim, 12.sp, FontWeight.Medium)
    }
}

private const val STATUS_HOLD_MS = 200L
private const val STATUS_OUT_MS = 200
/** The words a status line has places for; the last takes what is over. */
private const val STATUS_WORDS = 4
internal const val LOADING_AFTER_MS = 200L
private const val LOADING_SWEEP_MS = 1100

/** How far through its pass a loading bar's band of light is, 0 to 1. Read
 *  while drawing, so it moves without recomposing. */
@Composable
internal fun rememberLoadingSweep(): androidx.compose.runtime.State<Float> =
    rememberInfiniteTransition(label = "loading").animateFloat(
        0f, 1f,
        infiniteRepeatable(tween(LOADING_SWEEP_MS, easing = FastOutSlowInEasing)),
        label = "sweep",
    )

/** The band [at] its place, from just off one end to just off the other. */
internal fun androidx.compose.ui.graphics.drawscope.DrawScope.loadingBand(at: Float): Brush {
    val band = size.width * 0.4f
    val start = at * (size.width + band) - band
    return Brush.horizontalGradient(
        0f to Color.Transparent, 0.5f to Tonearm.text, 1f to Color.Transparent,
        startX = start, endX = start + band,
    )
}

/** A soft band of light running along a bar while something loads. */
@Composable
internal fun LoadingSweep() {
    val at = rememberLoadingSweep()
    Box(Modifier.fillMaxSize().drawBehind { drawRect(loadingBand(at.value)) })
}

@Composable
fun Controls(now: NowPlaying, controller: MediaController, core: Core) {
    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
        // Shuffle on the left and repeat on the right, as on the desktop,
        // each with a dot under it while on. The core mixes the queue
        // itself, so shuffle goes to it rather than through Media3.
        // The notification's, the car's and the watch's shuffle change it
        // too, so it follows the core.
        // Pressed again with shuffle on, it turns to smart shuffle, which
        // mixes in songs like the queue (the sparkle), then off, as the
        // desktop's button does.
        var shuffle by remember(core) { mutableStateOf(core.playback().shuffle) }
        var smart by remember(core) { mutableStateOf(core.playback().smart) }
        var dj by remember(core) { mutableStateOf(core.djState()) }
        LaunchedEffect(core) {
            while (true) {
                val p = core.playback()
                shuffle = p.shuffle
                smart = p.smart
                dj = core.djState()
                delay(500)
            }
        }
        // A Party guest's queue is the host's: shuffle and repeat are out
        // of reach, shown faint. A Tonearm Connect remote's reach the
        // device playing.
        val guest = now.party.isNotEmpty() && !now.connect
        // The narrowest phones have no room to spare.
        val gap = if (androidx.compose.ui.platform.LocalConfiguration.current.screenWidthDp < 360) 6.dp else 18.dp
        if (dj != DjState.OFF) {
            // Tonearm DJ has no order to shuffle: "Switch it up" instead.
            ModeButton(Icons.magicWand, dj == DjState.SWITCHING) {
                dj = DjState.SWITCHING
                core.djSwitch()
            }
        } else ModeButton(if (smart) Icons.sparkle else Icons.shuffle, shuffle && !guest, faint = guest) {
            if (shuffle && !smart) {
                smart = true
            } else {
                shuffle = !shuffle
                smart = false
            }
            core.cycleShuffle()
        }
        Spacer(Modifier.weight(1f))
        IconButton(Icons.rewind, IconRole.Transport, enabled = now.canMove) { controller.seekToPrevious() }
        Spacer(Modifier.width(gap))
        // Plain white glyphs, no disc behind play, as on the desktop.
        IconButton(if (now.playing) Icons.pause else Icons.play, IconRole.Play, enabled = now.canPause) {
            if (now.playing) controller.pause() else controller.play()
        }
        Spacer(Modifier.width(gap))
        IconButton(Icons.fastForward, IconRole.Transport, enabled = dj != DjState.PICKING && now.canMove) { controller.seekToNext() }
        Spacer(Modifier.weight(1f))
        if (dj != DjState.OFF) {
            // Nor anything to repeat: its picker, for another style.
            val cover = remember { core.djRow().cover }
            Box(Modifier.size(48.dp).clip(CircleShape).clickable { LiveDj.open = true }, contentAlignment = Alignment.Center) {
                Art(cover, 36.dp, CircleShape)
            }
            return@Row
        }
        val repeat = controller.repeatMode
        ModeButton(if (repeat == Player.REPEAT_MODE_ONE) Icons.repeatOne else Icons.repeat, repeat != Player.REPEAT_MODE_OFF && !guest, faint = guest) {
            controller.repeatMode = when (repeat) {
                Player.REPEAT_MODE_OFF -> Player.REPEAT_MODE_ALL
                Player.REPEAT_MODE_ALL -> Player.REPEAT_MODE_ONE
                else -> Player.REPEAT_MODE_OFF
            }
        }
    }
}

/** Shuffle or repeat: the accent and a dot under it while on. */
@Composable
private fun ModeButton(glyph: String, on: Boolean, faint: Boolean = false, onClick: () -> Unit) {
    Box(Modifier.size(48.dp).clip(Tonearm.iconShape).clickable(enabled = !faint, onClick = onClick).semantics { selected = on }, contentAlignment = Alignment.Center) {
        Icon(glyph, role = IconRole.Transport, tone = if (faint) IconTone.Off else if (on) IconTone.On else IconTone.Idle)
        if (on) {
            Box(
                Modifier.align(Alignment.BottomCenter).padding(bottom = 4.dp).size(5.dp)
                    .clip(CircleShape).background(Tonearm.accent),
            )
        }
    }
}

/** "m:ss", worded by the shared core as the desktop words it. */
fun clock(ms: Long): String = uniffi.tonearm_android.clockText(ms)

/** The cover as the full-screen view needs it: songs' links come sized for
 *  lists (544 square), which the screen-wide cover blew up soft. A YouTube
 *  Music cover is asked for at 1200; any other link is left as it is. */
/** A cover at the 544 the core sizes songs' covers to, as `bigCover` does. */
internal fun smallCover(url: String): String {
    if (!url.contains("googleusercontent.com") && !url.contains("ggpht.com")) return url
    val at = url.lastIndexOf('=')
    if (at < 0) return url
    return url.substring(0, at) + "=w544-h544-l90-rj"
}

internal fun bigCover(url: String): String {
    if (!url.contains("googleusercontent.com") && !url.contains("ggpht.com")) return url
    val at = url.lastIndexOf('=')
    if (at < 0) return url
    return url.substring(0, at) + "=w1200-h1200-l90-rj"
}

/** A line of [dp], taller as the phone's text size is larger. By how much
 *  its ordinary words grow: big sizes grow less. */
@Composable
internal fun lineHeight(dp: Int) = dp.dp * with(LocalDensity.current) { maxOf(1f, 16.sp.toDp() / 16.dp) }
