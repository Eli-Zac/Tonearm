package app.tonearm

import android.net.Uri
import androidx.compose.animation.core.FastOutSlowInEasing
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.tween
import androidx.compose.foundation.layout.requiredSize
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.platform.LocalContext
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.media3.common.C
import androidx.media3.common.MediaItem
import androidx.media3.common.Player
import androidx.media3.common.PlaybackException
import androidx.media3.exoplayer.DefaultRenderersFactory
import androidx.media3.exoplayer.ExoPlayer
import androidx.media3.exoplayer.mediacodec.MediaCodecDecoderException
import androidx.media3.exoplayer.mediacodec.MediaCodecSelector
import androidx.media3.exoplayer.mediacodec.MediaCodecUtil
import androidx.media3.ui.compose.PlayerSurface
import androidx.media3.ui.compose.SURFACE_TYPE_TEXTURE_VIEW
import java.io.File

/**
 * The album's moving cover from Apple Music, over the still one, as the
 * desktop's Now playing shows it: a short clip looping, silent. It fades in
 * over 450 ms once its first frame is drawn (the desktop's `motion-t`), so
 * the still cover never flashes away to nothing.
 *
 * Its own small player, apart from the music's: audio is switched off, so
 * it never decodes sound or asks for audio focus. It is let go when the
 * cover leaves the screen and pauses while the app is out of sight.
 *
 * Some devices' video decoders turn the clip down after taking it (the
 * emulator's hardware H.264 decoder fails on its first buffer), which left
 * the cover still. A decoder that fails is remembered and passed over, and
 * the clip starts again on the next one, usually the software decoder.
 */
@Composable
fun MotionCover(path: String, modifier: Modifier = Modifier) {
    val context = LocalContext.current
    // Bumped when a decoder fails, to build the player again without it.
    var attempt by remember(path) { mutableStateOf(0) }
    val player = remember(path, attempt) {
        val renderers = DefaultRenderersFactory(context)
            .setEnableDecoderFallback(true)
            .setMediaCodecSelector(WorkingDecoders)
        ExoPlayer.Builder(context, renderers).build().apply {
            trackSelectionParameters = trackSelectionParameters.buildUpon()
                .setTrackTypeDisabled(C.TRACK_TYPE_AUDIO, true)
                .build()
            volume = 0f
            repeatMode = Player.REPEAT_MODE_ONE
            setMediaItem(MediaItem.fromUri(Uri.fromFile(File(path))))
            prepare()
            playWhenReady = true
        }
    }
    var shown by remember(player) { mutableStateOf(false) }
    DisposableEffect(player) {
        val listener = object : Player.Listener {
            override fun onRenderedFirstFrame() {
                shown = true
            }

            override fun onPlayerError(error: PlaybackException) {
                var cause: Throwable? = error
                while (cause != null && cause !is MediaCodecDecoderException) cause = cause.cause
                val name = cause?.codecInfo?.name ?: return
                // Only try again while there is another decoder to try.
                if (WorkingDecoders.broken.add(name)) attempt++
            }
        }
        player.addListener(listener)
        onDispose {
            player.removeListener(listener)
            player.release()
        }
    }
    // Out of sight, the clip waits.
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    DisposableEffect(lifecycle, player) {
        val observer = LifecycleEventObserver { _, event ->
            when (event) {
                Lifecycle.Event.ON_STOP -> player.pause()
                Lifecycle.Event.ON_START -> player.play()
                else -> {}
            }
        }
        lifecycle.addObserver(observer)
        onDispose { lifecycle.removeObserver(observer) }
    }
    val alpha by animateFloatAsState(
        if (shown) 1f else 0f,
        tween(450, easing = FastOutSlowInEasing),
        label = "motion",
    )
    ShapedSurface(player, modifier.graphicsLayer { this.alpha = alpha })
}

/**
 * [player]'s picture, always in its own shape: it fills the box and crops
 * what overflows, or with [fit] sits whole inside it. A surface alone
 * stretches to the box. A texture view, so it clips to rounded corners and
 * fades.
 */
@Composable
private fun ShapedSurface(player: Player, modifier: Modifier, fit: Boolean = false) {
    var aspect by remember(player) { mutableFloatStateOf(aspectOf(player.videoSize) ?: (16f / 9f)) }
    DisposableEffect(player) {
        val sized = object : Player.Listener {
            override fun onVideoSizeChanged(videoSize: androidx.media3.common.VideoSize) {
                aspectOf(videoSize)?.let { aspect = it }
            }
        }
        player.addListener(sized)
        onDispose { player.removeListener(sized) }
    }
    androidx.compose.foundation.layout.BoxWithConstraints(
        modifier.clipToBounds(),
        contentAlignment = androidx.compose.ui.Alignment.Center,
    ) {
        val boxAspect = maxWidth / maxHeight
        val wider = if (fit) aspect > boxAspect else aspect < boxAspect
        val width = if (wider) maxWidth else maxHeight * aspect
        val height = if (wider) maxWidth / aspect else maxHeight
        PlayerSurface(
            player,
            modifier = Modifier.requiredSize(width, height),
            surfaceType = SURFACE_TYPE_TEXTURE_VIEW,
        )
    }
}

/**
 * A music video in the cover's place, in step with the song: the picture
 * alone, from YouTube, in its own silent player as [MotionCover]'s, kept to
 * the song's place. The music's own player goes on as before; this only
 * follows it, pausing with it and seeking when the two drift apart.
 * `failed` runs when the video won't play, to fall back to the cover.
 */
@Composable
fun VideoCover(
    stream: uniffi.tonearm_android.VideoStream,
    core: uniffi.tonearm_android.Tonearm,
    modifier: Modifier = Modifier,
    failed: () -> Unit = {},
    /** Its first frame is drawn: the cover can take the video's shape. */
    onShown: () -> Unit = {},
    /** Whole in the box (fullscreen), not filling it and cropped (the cover). */
    fit: Boolean = false,
) {
    val context = LocalContext.current
    var attempt by remember(stream.url) { mutableStateOf(0) }
    val player = remember(stream.url, attempt) {
        // Opened where the song is, ahead by about the time a picture takes
        // to be ready; the sync below waits for the song if it is early and
        // catches up if it is late, so it needs no jump of its own.
        val start = runCatching { core.playback() }.getOrNull()?.let {
            it.positionMs.toLong() + if (it.state == uniffi.tonearm_android.PlayState.PLAYING) OPEN_LEAD else 0L
        } ?: 0L
        SharedVideo.take(context, stream, attempt, start)
    }
    // Already drawing when handed over from the cover to fullscreen or back.
    var shown by remember(player) { mutableStateOf(SharedVideo.hasFrame(player)) }
    // Seen once in step with the song: a picture still waiting for it, or
    // catching up, would show a frozen frame.
    var inStep by remember(player) { mutableStateOf(shown) }
    val visible = shown && inStep
    if (visible) LaunchedEffect(player) { onShown() }
    DisposableEffect(player) {
        val listener = object : Player.Listener {
            override fun onRenderedFirstFrame() {
                SharedVideo.framed(player)
                shown = true
            }

            override fun onPlayerError(error: PlaybackException) {
                var cause: Throwable? = error
                while (cause != null && cause !is MediaCodecDecoderException) cause = cause.cause
                val name = cause?.codecInfo?.name
                if (name != null && WorkingDecoders.broken.add(name)) attempt++ else failed()
            }
        }
        player.addListener(listener)
        onDispose {
            player.removeListener(listener)
            SharedVideo.give(player)
        }
    }
    // Kept to the song: playing while it plays. A small drift is closed by
    // playing a little faster or slower; a picture ahead of the song waits
    // for it; a big one (a seek, a stall) by a jump aimed ahead by as long as
    // the last jump took to land, so it lands where the song is by then
    // instead of chasing it jump after jump. Each jump fetches the file
    // again, which is what froze a big picture for seconds.
    LaunchedEffect(player) {
        var lead = OPEN_LEAD
        var jumpedAt = 0L
        var landing = false
        var speed = 1f
        while (true) {
            val playback = runCatching { core.playback() }.getOrNull()
            if (playback != null) {
                val playing = playback.state == uniffi.tonearm_android.PlayState.PLAYING
                if (player.playbackState != Player.STATE_READY && player.playWhenReady != playing) player.playWhenReady = playing
                val song = playback.positionMs.toLong()
                if (player.playbackState == Player.STATE_READY) {
                    val drift = player.currentPosition - song
                    if (kotlin.math.abs(drift) <= 400) inStep = true
                    // Ahead of the song: held where it is until the song gets there.
                    val waiting = playing && drift in 150L..MOST_AHEAD
                    val going = playing && !waiting
                    if (player.playWhenReady != going) player.playWhenReady = going
                    if (landing) {
                        if (playing) lead = (lead - drift).coerceIn(0L, 3000L)
                        landing = false
                    }
                    val now = android.os.SystemClock.uptimeMillis()
                    var want = 1f
                    if (drift < -1500 || drift > MOST_AHEAD || (!playing && kotlin.math.abs(drift) > 100)) {
                        if (now - jumpedAt > 1500) {
                            player.seekTo(song + if (playing) lead else 0L)
                            jumpedAt = now
                            landing = true
                        }
                    } else if (playing && kotlin.math.abs(drift) > 60) {
                        want = (1f - drift / 1000f).coerceIn(0.75f, 1.33f)
                    }
                    if (want != speed) {
                        speed = want
                        player.setPlaybackSpeed(want)
                    }
                }
            }
            kotlinx.coroutines.delay(250)
        }
    }
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    DisposableEffect(lifecycle, player) {
        val observer = LifecycleEventObserver { _, event ->
            if (event == Lifecycle.Event.ON_STOP) player.pause()
        }
        lifecycle.addObserver(observer)
        onDispose { lifecycle.removeObserver(observer) }
    }
    val alpha by animateFloatAsState(
        if (visible) 1f else 0f,
        tween(450, easing = FastOutSlowInEasing),
        label = "video",
    )
    // The cover's box is filled, fullscreen shows all of it.
    ShapedSurface(player, modifier.graphicsLayer { this.alpha = alpha }, fit)
}

/** How far ahead of the song a picture opens: about the time it takes to be
 *  ready, a big one's first load included. */
private const val OPEN_LEAD = 3000L

/** The most a picture may be ahead of the song and wait for it, before it
 *  jumps back instead. */
private const val MOST_AHEAD = 4000L

/** A decoded picture's width over its height, or None before the size is known. */
private fun aspectOf(size: androidx.media3.common.VideoSize): Float? =
    if (size.width > 0 && size.height > 0) size.width * size.pixelWidthHeightRatio / size.height else null

/**
 * The music video's player, shared by the cover and the fullscreen view so
 * going fullscreen and back carries on with the picture already drawn
 * instead of a new player starting from black. Let go a moment after the
 * last view leaves it, so the one taking over finds it still there.
 */
private object SharedVideo {
    private class Held(val player: ExoPlayer, val key: String, var users: Int, var frame: Boolean)

    private val held = mutableListOf<Held>()
    private val main = android.os.Handler(android.os.Looper.getMainLooper())

    /** [startMs] is where the song is: the picture opens there, instead of at
     *  the file's start and then jumping, which fetched the file again and
     *  stalled it for seconds while a bigger one took over from the cover. */
    fun take(context: android.content.Context, stream: uniffi.tonearm_android.VideoStream, attempt: Int, startMs: Long): ExoPlayer {
        val key = "${stream.url}#$attempt"
        held.firstOrNull { it.key == key }?.let {
            it.users++
            return it.player
        }
        val renderers = DefaultRenderersFactory(context)
            .setEnableDecoderFallback(true)
            .setMediaCodecSelector(WorkingDecoders)
        // The link only opens for the client that asked for it.
        val http = androidx.media3.datasource.DefaultHttpDataSource.Factory()
            .setUserAgent(stream.userAgent.ifEmpty { null })
        val source = androidx.media3.exoplayer.source.DefaultMediaSourceFactory(context)
            .setDataSourceFactory(http)
        val player = ExoPlayer.Builder(context.applicationContext, renderers).setMediaSourceFactory(source).build().apply {
            trackSelectionParameters = trackSelectionParameters.buildUpon()
                .setTrackTypeDisabled(C.TRACK_TYPE_AUDIO, true)
                .build()
            volume = 0f
            setMediaItem(MediaItem.fromUri(stream.url), startMs)
            prepare()
        }
        held += Held(player, key, 1, false)
        return player
    }

    fun hasFrame(player: ExoPlayer) = held.any { it.player === player && it.frame }

    fun framed(player: ExoPlayer) {
        held.firstOrNull { it.player === player }?.frame = true
    }

    fun give(player: ExoPlayer) {
        val entry = held.firstOrNull { it.player === player } ?: return
        entry.users--
        main.postDelayed({
            if (entry.users <= 0 && held.remove(entry)) entry.player.release()
        }, 1500)
    }
}

/** Whether the phone is on a connection paid by the amount: mobile data,
 *  or a Wi-Fi marked as metered. */
fun isMetered(context: android.content.Context): Boolean {
    val manager = context.getSystemService(android.net.ConnectivityManager::class.java) ?: return true
    return manager.isActiveNetworkMetered
}

/** The device's decoders, less any that have failed on a clip before. */
private object WorkingDecoders : MediaCodecSelector {
    val broken: MutableSet<String> = java.util.Collections.synchronizedSet(mutableSetOf())

    override fun getDecoderInfos(mimeType: String, secure: Boolean, tunneling: Boolean) =
        MediaCodecUtil.getDecoderInfos(mimeType, secure, tunneling).filter { it.name !in broken }
}
