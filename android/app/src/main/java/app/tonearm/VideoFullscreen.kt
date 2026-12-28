package app.tonearm

import android.app.Activity
import android.content.pm.ActivityInfo
import android.content.res.Configuration
import android.provider.Settings
import android.view.OrientationEventListener
import androidx.activity.compose.BackHandler
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.waitForUpOrCancellation
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.material3.Text
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.WindowInsetsControllerCompat
import kotlinx.coroutines.delay

/**
 * A music video over the whole screen, as YouTube Music's: the fullscreen
 * button in the video's corner turns the phone's screen sideways and fills
 * it; turning the phone sideways while Now playing shows a video does too,
 * when the phone's auto-rotate is on. The same button, Back, or turning the
 * phone upright again comes back.
 */
object VideoScreen {
    /** The music video Now playing shows in the cover's place. */
    var stream by mutableStateOf<uniffi.tonearm_android.VideoStream?>(null)

    /** Over the whole screen. */
    var full by mutableStateOf(false)

    /** The next song's music video is on its way: the logo shows while it is
     *  found, rather than its cover. */
    var pending by mutableStateOf(false)

    /** Now playing is on screen: fullscreen ends when it goes. */
    var open by mutableStateOf(false)

    /** The playing song's cover, shown when it has no video. */
    var cover by mutableStateOf<String?>(null)

    /** Turned sideways by the button, so the screen is held there until the
     *  phone itself has been turned sideways and back upright. */
    var held by mutableStateOf(false)

    /** Left by the button while the phone was sideways: no going back in
     *  until it has been upright, or it would at once. */
    var waitUpright by mutableStateOf(false)

    /** The playing song's lyrics and the time into it, from Now playing,
     *  for the line along the fullscreen video's foot. */
    var lyrics by mutableStateOf<uniffi.tonearm_android.Lyrics?>(null)
    var time by mutableStateOf<androidx.compose.runtime.LongState?>(null)

    fun enter(activity: Activity?, byButton: Boolean) {
        if (stream == null) return
        full = true
        held = byButton
        waitUpright = false
        if (byButton) activity?.requestedOrientation = ActivityInfo.SCREEN_ORIENTATION_SENSOR_LANDSCAPE
    }

    fun exit(activity: Activity?, upright: Boolean) {
        if (!full) return
        full = false
        held = false
        if (upright) {
            waitUpright = false
            activity?.requestedOrientation = ActivityInfo.SCREEN_ORIENTATION_UNSPECIFIED
        } else {
            // Still sideways: kept upright until the phone is.
            waitUpright = true
            activity?.requestedOrientation = ActivityInfo.SCREEN_ORIENTATION_PORTRAIT
        }
    }
}

/** Four corners: pointing out to go fullscreen, in to come back. Drawn, as
 *  the icon font holds only the desktop's glyphs. */
@Composable
fun FullscreenGlyph(exit: Boolean, size: Dp = 18.dp) {
    Canvas(Modifier.size(size)) {
        val s = this.size.width
        val a = s * 0.06f
        val b = s * 0.34f
        val w = 2.dp.toPx()
        // Each corner as its point and the two ends of its arms.
        val corners = listOf(Offset(a, a) to Offset(1f, 1f), Offset(s - a, a) to Offset(-1f, 1f),
            Offset(s - a, s - a) to Offset(-1f, -1f), Offset(a, s - a) to Offset(1f, -1f))
        for ((point, toward) in corners) {
            // Coming back, each corner sits a little in and points out.
            val p = if (exit) Offset(point.x + toward.x * (b - a), point.y + toward.y * (b - a)) else point
            val arm = (b - a) * (if (exit) -1f else 1f)
            drawLine(Color.White, p, Offset(p.x + toward.x * arm, p.y), w, StrokeCap.Round)
            drawLine(Color.White, p, Offset(p.x, p.y + toward.y * arm), w, StrokeCap.Round)
        }
    }
}

/** Controls that a tap shows for 3 s and another tap hides; a press on one
 *  of them keeps them up another 3 s. */
private class TapShown {
    var visible by mutableStateOf(false)
    var at by mutableLongStateOf(0L)

    fun poke() {
        visible = true
        at = android.os.SystemClock.uptimeMillis()
    }
}

@Composable
private fun rememberTapShown(): TapShown {
    val shown = remember { TapShown() }
    LaunchedEffect(shown.visible, shown.at) {
        if (shown.visible) {
            delay(3000)
            shown.visible = false
        }
    }
    return shown
}

/** Watches for taps without taking them, so the cover's swipes and Now
 *  playing's pull down work as before. */
private fun Modifier.watchTaps(shown: TapShown) = pointerInput(shown) {
    awaitEachGesture {
        val down = awaitFirstDown(requireUnconsumed = false)
        val up = waitForUpOrCancellation() ?: return@awaitEachGesture
        if (up.uptimeMillis - down.uptimeMillis < 400) {
            if (shown.visible) shown.visible = false else shown.poke()
        }
    }
}

/** What sits over a picture: a see-through grey, lighter than a dark
 *  picture, as the chips are on a page, and still there on a white one. */
private fun Modifier.overPicture() = clip(Tonearm.iconShape).background(Color(0x995C5C5C))
    .border(1.dp, Color(0x1AFFFFFF), Tonearm.iconShape)

/** A button over a picture, in the shape of every button. */
@Composable
private fun OverButton(size: Dp = 40.dp, enabled: Boolean = true, onClick: () -> Unit, content: @Composable () -> Unit) {
    Box(
        Modifier.size(size).overPicture().clickable(enabled, onClick = onClick),
        contentAlignment = Alignment.Center,
    ) { content() }
}

/** Switch to video, or to audio while the music video plays, with the
 *  other version's mark: a tap plays the other from the same moment. */
@Composable
private fun VersionSwitch(isVideo: Boolean, onSwitch: () -> Unit) {
    PillButton(
        if (isVideo) "Switch to audio" else "Switch to video",
        small = true,
        overPicture = true,
        icon = { VersionMark(audio = isVideo) },
        onClick = onSwitch,
    )
}

/** The switch's mark, outlined: a note for the song, a screen with a play
 *  mark for the video. */
@Composable
private fun VersionMark(audio: Boolean) {
    androidx.compose.foundation.Canvas(Modifier.size(16.dp)) {
        val w = size.width
        val line = 1.6.dp.toPx()
        val stroke = androidx.compose.ui.graphics.drawscope.Stroke(line, cap = androidx.compose.ui.graphics.StrokeCap.Round, join = androidx.compose.ui.graphics.StrokeJoin.Round)
        val ink = Tonearm.text
        if (audio) {
            // A quaver: a head, its stem and the flag.
            drawCircle(ink, w * 0.17f, androidx.compose.ui.geometry.Offset(w * 0.3f, w * 0.78f), style = stroke)
            val path = androidx.compose.ui.graphics.Path().apply {
                moveTo(w * 0.47f, w * 0.78f)
                lineTo(w * 0.47f, w * 0.1f)
                lineTo(w * 0.85f, w * 0.24f)
                lineTo(w * 0.85f, w * 0.4f)
                lineTo(w * 0.47f, w * 0.27f)
            }
            drawPath(path, ink, style = stroke)
        } else {
            drawRoundRect(
                ink, androidx.compose.ui.geometry.Offset(line / 2, w * 0.15f),
                androidx.compose.ui.geometry.Size(w - line, w * 0.7f),
                androidx.compose.ui.geometry.CornerRadius(w * 0.12f), style = stroke,
            )
            val play = androidx.compose.ui.graphics.Path().apply {
                moveTo(w * 0.42f, w * 0.34f)
                lineTo(w * 0.66f, w * 0.5f)
                lineTo(w * 0.42f, w * 0.66f)
                close()
            }
            drawPath(play, ink)
        }
    }
}

/**
 * Over the playing song's cover, for 3 s after a tap: Switch to video (or
 * audio) in the bottom left when the song has its other version, and a
 * music video's fullscreen button in the bottom right.
 */
@Composable
fun CoverTapControls(video: Boolean, other: Boolean, isVideo: Boolean, onFull: () -> Unit, onSwitch: () -> Unit) {
    if (!video && !other) return
    val shown = rememberTapShown()
    Box(Modifier.fillMaxSize().watchTaps(shown)) {
        // The cover darkens from its foot while the buttons show, so they
        // stand out on any picture.
        AnimatedVisibility(shown.visible, enter = fadeIn(), exit = fadeOut(), modifier = Modifier.fillMaxSize()) {
            Box(
                Modifier.fillMaxSize().background(
                    Brush.verticalGradient(0f to Color(0x33000000), 0.55f to Color(0x59000000), 1f to Color(0xA6000000)),
                ),
            )
        }
        if (other) {
            AnimatedVisibility(
                shown.visible,
                enter = fadeIn(),
                exit = fadeOut(),
                modifier = Modifier.align(Alignment.BottomStart).padding(12.dp),
            ) {
                VersionSwitch(isVideo) { shown.poke(); onSwitch() }
            }
        }
        if (video) {
            AnimatedVisibility(
                shown.visible,
                enter = fadeIn(),
                exit = fadeOut(),
                modifier = Modifier.align(Alignment.BottomEnd).padding(10.dp),
            ) {
                OverButton(onClick = onFull) { FullscreenGlyph(exit = false) }
            }
        }
    }
}

/**
 * Over the fullscreen video: a tap shows, along the foot for 3 s, back,
 * play, next, the seek bar with its times, and the button to come back, in
 * one row, as YouTube's player.
 */
@Composable
private fun FullscreenControls(
    core: uniffi.tonearm_android.Tonearm,
    controller: androidx.media3.session.MediaController?,
    shown: TapShown,
    lyricsTimed: Boolean,
    lyricsOn: Boolean,
    onLyrics: () -> Unit,
    onExit: () -> Unit,
) {
    LaunchedEffect(Unit) { shown.poke() }
    // Where the song is, read while the controls show.
    var playback by remember { mutableStateOf<uniffi.tonearm_android.Playback?>(null) }
    var picking by remember { mutableStateOf(false) }
    LaunchedEffect(shown.visible) {
        while (shown.visible) {
            playback = runCatching { core.playback() }.getOrNull()
            picking = core.djState() == uniffi.tonearm_android.DjState.PICKING
            delay(250)
        }
    }
    var dragging by remember { mutableStateOf<Float?>(null) }
    Box(Modifier.fillMaxSize().watchTaps(shown)) {
        AnimatedVisibility(
            shown.visible,
            enter = fadeIn(),
            exit = fadeOut(),
            modifier = Modifier.align(Alignment.BottomCenter),
        ) {
            val p = playback
            val duration = (p?.durationMs ?: 0uL).toLong()
            val position = (p?.positionMs ?: 0uL).toLong()
            val playing = p?.state == uniffi.tonearm_android.PlayState.PLAYING
            val canMove = p?.canMove ?: true
            val canPause = p?.canPause ?: true
            val canNext = canMove && !picking
            androidx.compose.foundation.layout.Row(
                Modifier
                    .fillMaxWidth()
                    .background(Brush.verticalGradient(listOf(Color.Transparent, Color(0xB0000000))))
                    .navigationBarsPadding()
                    .padding(horizontal = 16.dp, vertical = 12.dp),
                horizontalArrangement = androidx.compose.foundation.layout.Arrangement.spacedBy(8.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                OverButton(enabled = canMove, onClick = { shown.poke(); controller?.seekToPrevious() }) {
                    Icon(Icons.rewind, role = IconRole.Control, tone = if (canMove) IconTone.Art else IconTone.Off, filled = true)
                }
                OverButton(size = 48.dp, enabled = canPause, onClick = {
                    shown.poke()
                    if (playing) controller?.pause() else controller?.play()
                }) {
                    Icon(if (playing) Icons.pause else Icons.play, role = IconRole.Nav, tone = if (canPause) IconTone.Art else IconTone.Off, filled = true)
                }
                OverButton(enabled = canNext, onClick = { shown.poke(); controller?.seekToNext() }) {
                    Icon(Icons.fastForward, role = IconRole.Control, tone = if (canNext) IconTone.Art else IconTone.Off, filled = true)
                }
                val at = dragging?.let { (it * duration).toLong() } ?: position
                Text(clock(at), color = Color.White, fontSize = 13.sp)
                SeekTrack(
                    dragging ?: if (duration > 0) position.toFloat() / duration else 0f,
                    Modifier.weight(1f),
                    // Stronger, to read over a light picture.
                    rest = Color(0x55FFFFFF),
                    fixed = !canMove,
                    onDrag = { shown.poke(); dragging = it },
                    onSeek = { shown.poke(); controller?.seekTo((it * duration).toLong()) },
                )
                Text(clock(duration), color = Color.White, fontSize = 13.sp)
                // The sung line over the video, on or off; greyed when no
                // lyrics are timed to this video.
                OverButton(onClick = { shown.poke(); if (lyricsTimed) onLyrics() }) {
                    Icon(
                        Icons.lyrics,
                        role = IconRole.Control,
                        tone = when {
                            !lyricsTimed -> IconTone.Off
                            lyricsOn -> IconTone.On
                            else -> IconTone.Art
                        },
                    )
                }
                OverButton(onClick = onExit) { FullscreenGlyph(exit = true) }
            }
        }
    }
}

/** Is the phone's auto-rotate on? Turning the phone only goes fullscreen
 *  then, as the screen itself would turn. */
private fun autoRotate(activity: Activity): Boolean =
    Settings.System.getInt(activity.contentResolver, Settings.System.ACCELEROMETER_ROTATION, 0) == 1

/**
 * The fullscreen video, over the whole app, and the watch on the phone's
 * turning. Kept above everything in the activity.
 */
@Composable
fun VideoFullscreenLayer(core: uniffi.tonearm_android.Tonearm, controller: androidx.media3.session.MediaController?) {
    val activity = LocalContext.current as? Activity
    val view = LocalView.current
    val landscape = LocalConfiguration.current.orientation == Configuration.ORIENTATION_LANDSCAPE
    // A tablet is held sideways to begin with, and has room for the page.
    val tablet = LocalConfiguration.current.smallestScreenWidthDp >= 600
    val stream = VideoScreen.stream
    val full = VideoScreen.full

    // The screen turned with the phone (auto-rotate on): a video goes
    // fullscreen sideways, and comes back upright.
    LaunchedEffect(landscape, stream != null) {
        if (landscape && !tablet && stream != null && !VideoScreen.full && !VideoScreen.waitUpright) {
            VideoScreen.enter(activity, byButton = false)
        } else if (!landscape && VideoScreen.full && !VideoScreen.held) {
            VideoScreen.exit(activity, upright = true)
        }
    }
    // Fullscreen stays through songs with no video, showing their cover, as
    // on the computer; only Now playing going away ends it.
    val pending = VideoScreen.pending
    val open = VideoScreen.open
    LaunchedEffect(open) {
        if (!open && VideoScreen.full) VideoScreen.exit(activity, upright = !landscape)
    }

    // The phone's own turning, while the screen is held one way: once a
    // held screen has seen the phone sideways, upright again comes back;
    // after the button left fullscreen sideways, upright lets the screen
    // turn freely again.
    val watching = (full && VideoScreen.held) || VideoScreen.waitUpright
    DisposableEffect(watching, activity) {
        if (!watching || activity == null) return@DisposableEffect onDispose {}
        var sawSideways = false
        val listener = object : OrientationEventListener(activity) {
            override fun onOrientationChanged(angle: Int) {
                if (angle == ORIENTATION_UNKNOWN) return
                val upright = angle <= 25 || angle >= 335
                val sideways = angle in 65..115 || angle in 245..295
                if (sideways) sawSideways = true
                if (VideoScreen.waitUpright && upright) {
                    VideoScreen.waitUpright = false
                    activity.requestedOrientation = ActivityInfo.SCREEN_ORIENTATION_UNSPECIFIED
                } else if (VideoScreen.full && VideoScreen.held && sawSideways && upright) {
                    VideoScreen.exit(activity, upright = true)
                }
            }
        }
        if (listener.canDetectOrientation()) listener.enable()
        onDispose { listener.disable() }
    }

    // The system bars hide, and the screen stays on, while it fills it.
    DisposableEffect(full, activity) {
        val window = activity?.window
        if (full && window != null) {
            val bars = WindowCompat.getInsetsController(window, view)
            bars.systemBarsBehavior = WindowInsetsControllerCompat.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
            bars.hide(WindowInsetsCompat.Type.systemBars())
            view.keepScreenOn = true
        }
        onDispose {
            if (full && window != null) {
                WindowCompat.getInsetsController(window, view).show(WindowInsetsCompat.Type.systemBars())
                view.keepScreenOn = false
            }
        }
    }

    if (!full) return
    BackHandler { VideoScreen.exit(activity, upright = !landscape) }
    val shown = rememberTapShown()
    var lyricsOn by remember(Prefs.version) { mutableStateOf(core.videoLyrics()) }
    val lyrics = VideoScreen.lyrics?.takeIf { it.synced }
    val time = VideoScreen.time
    // The picture up to 1080 lines, laid over the cover's 720 and fading
    // in once drawn.
    val sharper by androidx.compose.runtime.produceState<uniffi.tonearm_android.VideoStream?>(null, stream) {
        value = if (stream == null) null else kotlinx.coroutines.withContext(kotlinx.coroutines.Dispatchers.IO) {
            runCatching { core.musicVideoFull() }.getOrNull()?.takeIf { it.url != stream.url }
        }
    }
    // Once the sharper one shows, the cover's stops, so the two don't share
    // the connection and the decoder.
    var sharperShown by remember(sharper) { mutableStateOf(false) }
    var coverShown by remember(stream) { mutableStateOf(false) }
    Box(Modifier.fillMaxSize().background(Color.Black), contentAlignment = Alignment.Center) {
        // Whole on the black, in the video's own shape.
        val picture = Modifier.fillMaxSize()
        if (stream != null) {
            // The logo's wave until a picture is drawn over it.
            if (!coverShown && !sharperShown) {
                if (Connection.online) LogoLoader() else Dim(OFFLINE, 16.sp, lines = 2)
            }
            if (!sharperShown) VideoCover(stream, core, picture, onShown = { coverShown = true }, fit = true)
            sharper?.let { VideoCover(it, core, picture, onShown = { sharperShown = true }, fit = true) }
        } else if (pending) {
            LogoLoader()
        } else {
            // A song with no video: its cover over the flowing background,
            // as on Now playing.
            FlowingBackdrop(VideoScreen.cover, Modifier.fillMaxSize())
            coil3.compose.AsyncImage(
                model = VideoScreen.cover,
                contentDescription = null,
                contentScale = androidx.compose.ui.layout.ContentScale.Fit,
                modifier = picture,
            )
        }
        // The line being sung, centred along the foot, as on the desktop:
        // no box, the foot of the picture darkens behind it instead. It
        // rises over the controls while they show.
        if (lyricsOn && lyrics != null && time != null) {
            Box(
                Modifier
                    .align(Alignment.BottomCenter)
                    .fillMaxWidth()
                    .fillMaxHeight(0.33f)
                    .background(Brush.verticalGradient(
                        0f to Color.Transparent,
                        0.45f to Color(0x60000000),
                        1f to Color(0xC0000000),
                    )),
            )
            val lift by androidx.compose.animation.core.animateDpAsState(
                if (shown.visible) 76.dp else 24.dp,
                androidx.compose.animation.core.tween(250),
                label = "lift",
            )
            VideoLyricLine(
                lyrics,
                time,
                size = if (landscape) 24.sp else 20.sp,
                modifier = Modifier
                    .align(Alignment.BottomCenter)
                    .navigationBarsPadding()
                    .padding(start = 48.dp, end = 48.dp, bottom = lift),
            )
        }
        FullscreenControls(
            core,
            controller,
            shown,
            lyricsTimed = lyrics != null,
            lyricsOn = lyricsOn,
            onLyrics = {
                lyricsOn = !lyricsOn
                core.setVideoLyrics(lyricsOn)
                // Not Prefs.changed(): that looks the lyrics up again.
                Prefs.syncSoon(core)
            },
        ) { VideoScreen.exit(activity, upright = !landscape) }
    }
}
