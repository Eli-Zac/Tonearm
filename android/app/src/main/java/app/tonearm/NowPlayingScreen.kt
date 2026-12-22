package app.tonearm

import uniffi.tonearm_android.playStatusBusy
import uniffi.tonearm_android.playStatusParts
import uniffi.tonearm_android.playStatusSame
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.geometry.Offset
import androidx.compose.animation.core.Animatable
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.animation.core.spring
import androidx.compose.animation.core.FastOutSlowInEasing
import androidx.compose.animation.core.RepeatMode
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.infiniteRepeatable
import androidx.compose.animation.core.rememberInfiniteTransition
import androidx.compose.animation.core.tween
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.gestures.detectVerticalDragGestures
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.ui.draw.blur
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.LinkAnnotation
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextLinkStyles
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withLink
import androidx.compose.material3.Text
import uniffi.tonearm_android.Link
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.media3.common.Player
import androidx.media3.session.MediaController
import coil3.compose.AsyncImage
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import uniffi.tonearm_android.CastState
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
    /** Swiped off the bottom: already gone, so no closing slide after. */
    onSwipedAway: () -> Unit = {},
    /** Whether it is meant to be showing: opened again, it comes back
     *  from wherever the last swipe left it. */
    open: Boolean = true,
    /** A developer account's Auto mix just heard: its one-tap rating
     *  takes the panel buttons' row until answered. */
    rateMix: Boolean = false,
    onRated: () -> Unit = {},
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
    // Looked up again when Settings change the translation. The lyrics'
    // own translation comes with them; Google Translate's for the rest of
    // the lines follows when it has come, as on the desktop.
    val lyrics by produceState<LyricsState>(LyricsState.Loading, now.id, Prefs.version) {
        val id = now.id
        val shown = value
        // Same song, a new translation: the lines stay up meanwhile.
        if (shown !is LyricsState.Found || shownLyricsFor != id) value = LyricsState.Loading
        val found = if (id == null) null else withContext(Dispatchers.IO) {
            runCatching { core.lyrics(id, title, artist, 0f) }.getOrNull()
        }
        shownLyricsFor = id
        value = found?.let { LyricsState.Found(it) } ?: LyricsState.None
        if (found != null && id != null) {
            withContext(Dispatchers.IO) { runCatching { core.translatedLyrics(id) }.getOrNull() }
                ?.let { value = LyricsState.Found(it) }
        }
    }
    // The time into the song, every frame, for the lyrics.
    val time = rememberSongTime(controller, now.playing, now.id ?: "")
    // The song's bass hits, for the cover's pulse (Settings > Customization),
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
    // Swiped down, the screen follows the finger. Let go past a quarter of
    // the way, or with a downward flick, it slides the rest of the way off;
    // otherwise it springs back.
    // Never above the top: a swipe up has nothing to show, and a flick up
    // used to send the spring back past the top and bounce off it.
    val pulled = remember { Animatable(0f).apply { updateBounds(lowerBound = 0f) } }
    val scope = rememberCoroutineScope()
    var height by remember { mutableIntStateOf(0) }
    val flick = with(LocalDensity.current) { 1000.dp.toPx() }
    // Once it is going, the swipe's catcher goes too: it stays the size
    // of the screen while the page slides off, and would take the taps
    // meant for the mini-player under it.
    var closing by remember { mutableStateOf(false) }
    LaunchedEffect(open) {
        if (open) {
            closing = false
            pulled.snapTo(0f)
        }
    }
    Box(
        Modifier
            .fillMaxSize()
            .onSizeChanged { height = it.height }
            // Before the layer moves, so the finger is measured on the
            // screen, not on the sliding page.
            .then(if (closing) Modifier else Modifier.pointerInput(Unit) {
                val tracker = androidx.compose.ui.input.pointer.util.VelocityTracker()
                val settle = {
                    val speed = tracker.calculateVelocity().y
                    tracker.resetTracking()
                    scope.launch {
                        if (pulled.value > height / 4f || speed > flick) {
                            closing = true
                            pulled.animateTo(height.toFloat(), tween(220, easing = FastOutSlowInEasing), speed)
                            onSwipedAway()
                            onClose()
                        } else {
                            pulled.animateTo(0f, spring(stiffness = 600f), speed)
                        }
                    }
                }
                detectVerticalDragGestures(
                    onDragEnd = { settle() },
                    onDragCancel = { settle() },
                ) { change, amount ->
                    tracker.addPosition(change.uptimeMillis, change.position)
                    scope.launch { pulled.snapTo((pulled.value + amount).coerceAtLeast(0f)) }
                }
            })
            .graphicsLayer { translationY = pulled.value }
            .background(Tonearm.bg),
    ) {
        // The desktop's expanded Now playing background, flowing.
        FlowingBackdrop(cover, Modifier.fillMaxSize())
        Column(
            Modifier.fillMaxSize().systemBarsPadding().padding(horizontal = 24.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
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
                val from by produceState<uniffi.tonearm_android.PlayingFrom?>(null, core) {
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
            val coverT by animateFloatAsState(if (panel == Panel.Cover) 1f else 0f, tween(220, easing = panelEasing))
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
                        )
                        // A few lines from where the song is, under the cover,
                        // as on the desktop. Tap them for the lyrics.
                        // The room is kept from the start, with bars standing
                        // in while they load, so the cover never shifts.
                        Spacer(Modifier.height(20.dp))
                        androidx.compose.animation.AnimatedContent(lyrics, transitionSpec = { lyricsSwap() }, label = "lyrics") { state ->
                            val shownTime = heldWhileLeaving(time, transition.targetState == androidx.compose.animation.EnterExitState.PostExit)
                            when (state) {
                                is LyricsState.Found ->
                                    LyricsPreview(state.lyrics, shownTime, height = lyricsHeight, felt = panel == Panel.Cover, onOpen = { onPanel(Panel.Lyrics) })
                                LyricsState.Loading -> LyricsSkeleton(lyricsHeight)
                                else -> Spacer(Modifier.height(lyricsHeight))
                            }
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
                    LyricsPane(lyrics, controller, time, Modifier.fillMaxSize().graphicsLayer {
                        alpha = lyricsT
                        translationY = (1f - lyricsT) * rise
                    })
                }
            }
            Spacer(Modifier.height(16.dp))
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
                    Box(Modifier.fillMaxWidth().height(30.dp), contentAlignment = Alignment.CenterStart) {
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
                    Box(Modifier.fillMaxWidth().height(24.dp), contentAlignment = Alignment.CenterStart) {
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
            var plays by remember { mutableStateOf(-1L) }
            LaunchedEffect(core) {
                while (true) {
                    plays = withContext(Dispatchers.IO) { runCatching { core.lastfmPlays() }.getOrDefault(-1L) }
                    delay(1000)
                }
            }
            Box(Modifier.fillMaxWidth().height(22.dp), contentAlignment = Alignment.CenterStart) {
                if (now.party.isNotEmpty()) {
                    // A remote's "Playing on …", with the count after it.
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
            SeekBar(now, controller)
            Spacer(Modifier.height(18.dp))
            Controls(now, controller, core)
            Spacer(Modifier.height(10.dp))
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
                    Modifier.size(48.dp).clip(Tonearm.iconShape).clickable(onClick = onCast),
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

/** Two faint lines, gently pulsing, where the lyrics preview will be. */
@Composable
private fun LyricsSkeleton(height: androidx.compose.ui.unit.Dp) {
    Column(Modifier.fillMaxWidth().height(height), verticalArrangement = Arrangement.spacedBy(12.dp)) {
        TextSkeleton(0.72f, 18.dp, SONG_SKELETON_WAIT)
        TextSkeleton(0.46f, 18.dp, SONG_SKELETON_WAIT)
    }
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

/** The song's artists, each name opening their page where YouTube Music
 *  links one, as the desktop's artist line does. */
@Composable
private fun ArtistLine(artists: List<Link>, fallback: String, onOpen: (String, String) -> Unit) {
    val style = TextStyle(fontFamily = Tonearm.font, fontWeight = FontWeight.Medium, fontSize = 17.sp, color = Tonearm.dim)
    if (artists.none { it.id != null }) {
        Title(fallback, size = 17.sp, weight = FontWeight.Medium, color = Tonearm.dim)
        return
    }
    val text = buildAnnotatedString {
        artists.forEachIndexed { i, artist ->
            if (i > 0) append(", ")
            val id = artist.id
            if (id == null) {
                append(artist.name)
            } else {
                // Looks just like the rest of the line: no colour, no underline.
                val plain = TextLinkStyles(SpanStyle(color = Tonearm.dim, textDecoration = TextDecoration.None))
                withLink(LinkAnnotation.Clickable(id, plain) { onOpen(id, artist.name) }) { append(artist.name) }
            }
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
    var spanOf by remember { mutableStateOf<Pair<String?, List<Long>>>(null to emptyList()) }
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
    Column(Modifier.fillMaxWidth()) {
        SeekTrack(
            shown,
            loading = waiting && dragging == null,
            marks = { thick -> MixMarks(now.id, mark, thick) },
            onDrag = { dragging = it },
            onSeek = { if (duration > 0) seek((it * duration).toLong()) },
        )
        Box(Modifier.fillMaxWidth()) {
            val at = dragging?.let { (it * duration).toLong() } ?: position
            Dim(clock(at), 12.sp, modifier = Modifier.align(Alignment.CenterStart))
            PlayStatus(Modifier.align(Alignment.Center).padding(horizontal = 40.dp))
            Dim(if (duration > 0) clock(duration) else "", 12.sp, modifier = Modifier.align(Alignment.CenterEnd))
        }
        PlayStatusDetails()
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

/**
 * Between the times, under the seek bar: what the player is doing, from the
 * core (Buffering, Mixing, Analysing, or the quality it streams at). It
 * stays where it is: one status fades out on the spot, then the next fades
 * in. The busy ones have a band of light running across the words.
 */
@Composable
private fun PlayStatus(modifier: Modifier = Modifier) {
    val core = androidx.compose.ui.platform.LocalContext.current.tonearmCore
    var wanted by remember { mutableStateOf("") }
    LaunchedEffect(core) {
        var last = ""
        while (true) {
            val now = withContext(Dispatchers.IO) { runCatching { core.playStatus() }.getOrDefault("") }
            // Held a moment before it shows, so a song found at once doesn't
            // flash Buffering, nor a quick analysis Analysing.
            if (playStatusSame(now, last)) wanted = now
            last = now
            delay(250)
        }
    }
    StatusWords(wanted, modifier)
}

/** Under it, what Developer options adds about where the song comes from.
 *  Its room is there for as long as any of them is on. */
@Composable
private fun PlayStatusDetails() {
    val core = androidx.compose.ui.platform.LocalContext.current.tonearmCore
    var details by remember { mutableStateOf<String?>(null) }
    LaunchedEffect(core) {
        while (true) {
            details = withContext(Dispatchers.IO) { runCatching { core.playStatusDetails() }.getOrNull() }
            // Often while a percentage counts up, to show each one.
            delay(if (details?.let(::playStatusBusy) == true) 40 else 250)
        }
    }
    details?.let { words ->
        Box(Modifier.fillMaxWidth().height(18.dp), contentAlignment = Alignment.Center) { StatusWords(words) }
    }
}

/** A status that fades out, changes and fades in on the spot; one whose
 *  numbers alone move just changes them. */
@Composable
private fun StatusWords(wanted: String, modifier: Modifier = Modifier) {
    // The words on show and how visible they are: out to nothing, the
    // words swapped, then back in.
    var shown by remember { mutableStateOf("") }
    val alpha = remember { Animatable(0f) }
    LaunchedEffect(wanted) {
        if (playStatusSame(wanted, shown) && alpha.value == 1f) {
            shown = wanted
            return@LaunchedEffect
        }
        if (shown.isNotEmpty()) alpha.animateTo(0f, tween(200))
        shown = wanted
        if (wanted.isNotEmpty()) alpha.animateTo(1f, tween(240))
    }
    if (shown.isEmpty()) return
    val busy = remember(shown) { playStatusBusy(shown) }
    // Where the band of light is, 0 to 1 across the words and a little past.
    // Read only while drawing.
    val sweep = if (busy) {
        rememberInfiniteTransition(label = "status shine")
            .animateFloat(-0.4f, 1.4f, infiniteRepeatable(tween(1400, easing = androidx.compose.animation.core.LinearEasing)), label = "shine")
    } else null
    // A song downloaded by hand shows a download mark rather than the word,
    // so its quality fits between the times.
    val downloaded = shown.startsWith("Downloaded")
    val words = if (downloaded) shown.removePrefix("Downloaded").removePrefix(" • ") else shown
    Box(modifier, contentAlignment = Alignment.Center) {
        Row(
            verticalAlignment = Alignment.CenterVertically,
            modifier = Modifier.graphicsLayer { this.alpha = alpha.value },
        ) {
        if (downloaded) {
            Icon(Icons.download, role = IconRole.Mark, tone = IconTone.Idle, filled = true)
            if (words.isNotEmpty()) Spacer(Modifier.width(5.dp))
        }
        val parts = remember(words) { playStatusParts(words) }
        Row(
            verticalAlignment = Alignment.CenterVertically,
            modifier = Modifier
                .graphicsLayer {
                    // Drawn on its own, so the light lands on the words only.
                    if (sweep != null) compositingStrategy = androidx.compose.ui.graphics.CompositingStrategy.Offscreen
                }
                .then(
                    if (sweep == null) Modifier else Modifier.drawWithContent {
                        drawContent()
                        val band = size.width * 0.35f
                        val x = sweep.value * size.width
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
                    },
                ),
        ) {
            for (part in parts) {
                Text(
                    part.text,
                    color = Tonearm.dim,
                    fontFamily = Tonearm.font,
                    fontSize = 12.sp,
                    fontWeight = FontWeight.Medium,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                part.percent?.let { Odometer(it.toFloat(), 0, Tonearm.dim, 12.sp, FontWeight.Medium) }
            }
        }
        if (shown == "Mixing") MixHeard()
        }
    }
}

/** The tempo and key heard as a mix moves them, beside Mixing, each digit
 *  rolling to the next. */
@Composable
private fun MixHeard() {
    val core = androidx.compose.ui.platform.LocalContext.current.tonearmCore
    var heard by remember { mutableStateOf<uniffi.tonearm_android.SongTempo?>(null) }
    LaunchedEffect(core) {
        while (true) {
            // A moment with no reading keeps the last: the line says Mixing
            // until the mix ends, and this with it.
            withContext(Dispatchers.IO) { runCatching { core.mixHeard() }.getOrNull() }?.let { heard = it }
            delay(100)
        }
    }
    val now = heard ?: return
    val tempo = now.bpm.toFloatOrNull() ?: return
    Bullet(12.sp)
    Odometer(tempo, 1, Tonearm.dim, 12.sp, FontWeight.Medium)
    Text(" BPM", color = Tonearm.dim, fontFamily = Tonearm.font, fontSize = 12.sp, fontWeight = FontWeight.Medium)
    if (now.key.isNotEmpty()) {
        Spacer(Modifier.width(6.dp))
        RollingText(now.key, Tonearm.dim, 12.sp, FontWeight.Medium)
    }
}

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
        LaunchedEffect(core) {
            while (true) {
                val p = core.playback()
                shuffle = p.shuffle
                smart = p.smart
                delay(500)
            }
        }
        // A Party guest's queue is the host's: shuffle and repeat are out
        // of reach, shown faint. A Tonearm Connect remote's reach the
        // device playing.
        val guest = now.party.isNotEmpty() && !now.connect
        ModeButton(if (smart) Icons.sparkle else Icons.shuffle, shuffle && !guest, faint = guest) {
            if (shuffle && !smart) {
                smart = true
            } else {
                shuffle = !shuffle
                smart = false
            }
            core.cycleShuffle()
        }
        Spacer(Modifier.weight(1f))
        IconButton(Icons.rewind, IconRole.Transport) { controller.seekToPrevious() }
        Spacer(Modifier.width(18.dp))
        // Plain white glyphs, no disc behind play, as on the desktop.
        IconButton(if (now.playing) Icons.pause else Icons.play, IconRole.Play) {
            if (now.playing) controller.pause() else controller.play()
        }
        Spacer(Modifier.width(18.dp))
        IconButton(Icons.fastForward, IconRole.Transport) { controller.seekToNext() }
        Spacer(Modifier.weight(1f))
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
    Box(Modifier.size(48.dp).clip(Tonearm.iconShape).clickable(enabled = !faint, onClick = onClick), contentAlignment = Alignment.Center) {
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
