package app.tonearm

import android.content.ComponentName
import android.graphics.Color as AndroidColor
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.result.contract.ActivityResultContracts
import androidx.activity.SystemBarStyle
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.AnimationSpec
import androidx.compose.animation.core.animate
import kotlinx.coroutines.Job
import androidx.compose.animation.core.spring
import androidx.compose.animation.core.tween
import androidx.compose.foundation.Image
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.graphics.ColorFilter
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withStyle
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.detectHorizontalDragGestures
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.media3.common.MediaMetadata
import androidx.media3.common.Player
import androidx.media3.common.util.UnstableApi
import androidx.media3.session.MediaController
import androidx.media3.session.SessionToken
import com.google.common.util.concurrent.ListenableFuture
import com.google.common.util.concurrent.MoreExecutors
import androidx.compose.ui.platform.LocalContext
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import androidx.lifecycle.lifecycleScope
import kotlin.math.roundToInt

@UnstableApi
class MainActivity : ComponentActivity() {
    private var controllerFuture: ListenableFuture<MediaController>? = null
    /** The media session, as the screen sees it. Null until connected. */
    private var controller by mutableStateOf<MediaController?>(null)

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        // Before anything that may be what closes it.
        if (StartGuard.closing(this)) {
            startActivity(android.content.Intent(this, RescueActivity::class.java))
            finish()
            return
        }
        val core = tonearmCore
        // Only a screen the user opened picks up what played elsewhere.
        if (savedInstanceState == null) core.checkPlayedElsewhere()
        Connection.start(applicationContext)
        DownloadsJob.schedule(applicationContext)
        // Light status bar icons on the dark background.
        enableEdgeToEdge(
            statusBarStyle = SystemBarStyle.dark(AndroidColor.TRANSPARENT),
            navigationBarStyle = SystemBarStyle.dark(AndroidColor.TRANSPARENT),
        )
        finder = CastFinder(this, core)
        SmoothMotion.apply(this)
        // Friends' popups become notifications while the app is away.
        FriendsAlerts.start(this, core)
        setContent {
            TonearmTheme {
                // The setup screen stands in for the app while a step is due,
                // and comes back after signing out (docs/onboarding.md).
                var ready by remember { mutableStateOf(core.onboardingSteps().isEmpty()) }
                LaunchedEffect(ready) {
                    while (ready) {
                        kotlinx.coroutines.delay(2000)
                        if (core.onboardingSteps().any { it.toInt() <= 2 }) ready = false
                    }
                }
                if (!ready) {
                    OnboardingScreen(core) { ready = true }
                    return@TonearmTheme
                }
                androidx.compose.foundation.layout.Box {
                    App(core, controller) {
                        if (!LocalNetwork.allowed) localNetwork.launch(LocalNetwork.PERMISSION)
                    }
                    // A music video over the whole screen, above everything.
                    VideoFullscreenLayer(core, controller)
                }
            }
        }
        // Only as first asked: Android hands the same link or voice request
        // back when it closed the app and opens it again.
        val again = savedInstanceState != null || intent.flags and android.content.Intent.FLAG_ACTIVITY_LAUNCHED_FROM_HISTORY != 0
        if (!again) joinParty(intent)
    }

    override fun onNewIntent(intent: android.content.Intent) {
        super.onNewIntent(intent)
        joinParty(intent)
    }

    /** A Party link opened the app (a phone camera's scan, or a link in a
     *  message): the join sheet asks where to listen, and joins on Join. */
    private fun joinParty(intent: android.content.Intent?) {
        if (intent == null) return
        voiceAsked(intent)?.let { asked ->
            intent.action = null
            val core = tonearmCore
            lifecycleScope.launch {
                try {
                    kotlinx.coroutines.withContext(kotlinx.coroutines.Dispatchers.IO) {
                        val pick = core.voicePick(asked)
                        if (pick.songs.isEmpty()) {
                            core.resume()
                        } else {
                            core.playingFromNext(pick.from)
                            core.setQueue(pick.songs, 0u)
                        }
                    }
                } catch (e: Exception) {
                    android.widget.Toast.makeText(this@MainActivity, e.message ?: "Nothing to play", android.widget.Toast.LENGTH_LONG).show()
                }
            }
            return
        }
        intent.getStringExtra("greet_name")?.let { greetForTesting(it) }
        if (intent.getBooleanExtra("preview_update", false)) {
            intent.removeExtra("preview_update")
            Updater.preview(applicationContext)
            return
        }
        if (intent.getBooleanExtra(Updater.SHOW, false)) {
            intent.removeExtra(Updater.SHOW)
            Updater.prompt = true
            return
        }
        // For testing the shared analyses on the server: forgets this
        // phone's own (`--ez forget_analyses true`).
        if (intent.getBooleanExtra("forget_analyses", false)) {
            intent.removeExtra("forget_analyses")
            val gone = tonearmCore.forgetAnalyses()
            android.widget.Toast.makeText(this, "Forgot $gone song analyses", android.widget.Toast.LENGTH_LONG).show()
            return
        }
        // A link shared to Tonearm as text (YouTube Music's own share puts
        // words first): what it leads to opens, or a message says why not.
        val shared = intent.getStringExtra(android.content.Intent.EXTRA_TEXT)
            ?.let { Regex("https://\\S+").findAll(it).map { m -> m.value }.toList().let { links -> links.firstOrNull { l -> uniffi.tonearm_android.isInviteLink(l) } ?: links.firstOrNull() ?: it } }
        // A plain playlist link opens the playlist, through the same way.
        val opened = intent.data?.takeIf { it.path == "/playlist" && it.getQueryParameter("list") != null }?.toString()
        (opened ?: shared)?.let {
            intent.data = null
            intent.removeExtra(android.content.Intent.EXTRA_TEXT)
            InviteLinks.pending = it
            return
        }
        val link = intent.data?.toString() ?: return
        val core = tonearmCore
        // A shared transition: plays its two songs, mixed as shared.
        core.transitionIdFrom(link)?.let { id ->
            intent.data = null
            lifecycleScope.launch {
                try {
                    kotlinx.coroutines.withContext(kotlinx.coroutines.Dispatchers.IO) { core.openSharedTransition(id) }
                } catch (e: Exception) {
                    android.widget.Toast.makeText(this@MainActivity, e.message ?: "Couldn't open the transition", android.widget.Toast.LENGTH_LONG).show()
                }
            }
            return
        }
        // A friend link, or a Friends notification.
        if (FriendLinks.take(core, link)) {
            intent.data = null
            return
        }
        val code = core.partyCodeFrom(link) ?: return
        // Once: the same intent comes back when the screen is rebuilt.
        intent.data = null
        PartyLinks.pending = code
    }

    /** Looks for Cast devices while the app is on screen. */
    private var finder: CastFinder? = null

    private val localNetwork = registerForActivityResult(ActivityResultContracts.RequestPermission()) {
        LocalNetwork.refresh(this)
        findDevices()
    }

    /** Only when allowed: Android 17 answers a search without it with a
     *  list of devices of its own over the app. */
    private fun findDevices() {
        if (LocalNetwork.allowed) finder?.start()
    }

    override fun onStart() {
        super.onStart()
        AppVisible.on = true
        Updater.showQuestion(this)
        Season.refresh(tonearmCore)
        LocalNetwork.refresh(this)
        findDevices()
        val token = SessionToken(this, ComponentName(this, PlaybackService::class.java))
        val future = MediaController.Builder(this, token).buildAsync()
        controllerFuture = future
        future.addListener({ controller = future.get() }, MoreExecutors.directExecutor())
    }

    override fun onStop() {
        AppVisible.on = false
        StartGuard.opened(this)
        WidgetUpdater.screenOn(this)
        finder?.stop()
        controller = null
        controllerFuture?.let(MediaController::releaseFuture)
        controllerFuture = null
        super.onStop()
    }

    /** Closed for good (swiped off the recent apps), not turned or
     *  rebuilt: the next open starts anew, even with nothing playing, when
     *  the service isn't there to hear of it. */
    override fun onDestroy() {
        if (isFinishing) Reopen.taskRemoved()
        super.onDestroy()
    }
}

/** What the screen shows of the player, kept up to date from the session. */
class NowPlaying(
    /** The song's video id. */
    val id: String?,
    val meta: MediaMetadata?,
    val playing: Boolean,
    val loading: Boolean,
    /** Where the song is, kept apart: it moves every tick, and read from
     *  this state only what draws it recomposes, not the whole app. */
    private val clock: LongState,
    val duration: Long,
    val error: String?,
    val index: Int,
    /** The core's queue version: it moves whenever the queue changes, as
     *  when a song's radio arrives after the song has started. */
    val queueVersion: ULong = 0uL,
    /** "In Eli's Party" while a guest in a Party: the player is a remote
     *  for the host. Empty otherwise. */
    val party: String = "",
    /** A Tonearm Connect remote: `party` is that device's name, and
     *  shuffle and repeat reach that device too. */
    val connect: Boolean = false,
    /** The player's queue length and repeat mode, read where the screens
     *  draw from the controller: here so a change shows. */
    val count: Int = 0,
    val repeat: Int = Player.REPEAT_MODE_OFF,
    /** Off for a Party guest where only the host skips and seeks, or with
     *  nothing of their own to pause. */
    val canMove: Boolean = true,
    val canPause: Boolean = true,
) {
    val position: Long get() = clock.longValue

    /** All but the position the same: nothing to recompose for. */
    fun same(other: NowPlaying?): Boolean = other != null &&
        id == other.id && meta == other.meta && playing == other.playing &&
        loading == other.loading && duration == other.duration && error == other.error &&
        index == other.index && queueVersion == other.queueVersion && party == other.party &&
        connect == other.connect && count == other.count && repeat == other.repeat &&
        canMove == other.canMove && canPause == other.canPause
}

@Composable
fun rememberNowPlaying(controller: MediaController?, core: uniffi.tonearm_android.Tonearm): NowPlaying? {
    var now by remember { mutableStateOf<NowPlaying?>(null) }
    val clock = remember { mutableLongStateOf(0L) }
    LaunchedEffect(controller) {
        val c = controller ?: run { now = null; return@LaunchedEffect }
        fun read() {
            val playback = core.playback()
            clock.longValue = core.positionNowMs().toLong()
            val place = TonearmPlayer.placeOf(c.currentMediaItem).takeIf { it >= 0 } ?: c.currentMediaItemIndex
            val next = if (c.mediaItemCount == 0) null else NowPlaying(
                id = c.currentMediaItem?.mediaId,
                // The item's own details, not the player's: on a skip the
                // controller moves to the next item at once, while its
                // metadata stays the last song's until the session answers.
                meta = c.currentMediaItem?.mediaMetadata ?: c.mediaMetadata,
                playing = c.playWhenReady && c.playbackState != Player.STATE_ENDED,
                loading = c.playbackState == Player.STATE_BUFFERING,
                clock = clock,
                duration = c.duration,
                // From the core: the player keeps errors from Media3.
                error = playback.takeIf { it.state == uniffi.tonearm_android.PlayState.FAILED }
                    ?.error?.ifEmpty { "Couldn't play this song" },
                // The place in the whole queue: the player's playlist starts
                // at the song playing (see TonearmPlayer.playlist).
                index = place,
                queueVersion = playback.version,
                party = playback.party,
                connect = playback.connect,
                count = place - c.currentMediaItemIndex + c.mediaItemCount,
                repeat = c.repeatMode,
                canMove = playback.canMove,
                canPause = playback.canPause,
            )
            // A new object only when something besides the position moved:
            // every tick otherwise recomposed the app from the top, which
            // stuttered the mini player's slide.
            if (next == null || !next.same(now)) now = next
        }
        val listener = object : Player.Listener {
            override fun onEvents(player: Player, events: Player.Events) = read()
        }
        c.addListener(listener)
        try {
            while (true) {
                read()
                delay(250)
            }
        } finally {
            c.removeListener(listener)
        }
    }
    return now
}

/**
 * The song playing, in an island above the tabs, as Spotify's and YouTube
 * Music's: the song (cover, "title • artist", and under it where it plays)
 * then the Devices button and play/pause. Tapping it opens Now Playing.
 *
 * Swiping slides the song, not the island: the next song comes in from
 * the right as the finger goes left, the one before from the left. Let go
 * far enough (or flicked) and it carries on over to that song, which then
 * plays; short of it, it slides back. With no song that way it only gives
 * a little.
 */
@Composable
fun MiniPlayer(
    now: NowPlaying,
    controller: MediaController,
    cast: uniffi.tonearm_android.CastState?,
    connect: uniffi.tonearm_android.ConnectView?,
    onDevices: () -> Unit,
    modifier: Modifier = Modifier,
    /** Add to playlist; [saved] while the song is liked or just saved. */
    saved: Boolean = false,
    onSave: () -> Unit = {},
    onOpen: () -> Unit,
) {
    val output = rememberOutputDevice()
    val car = rememberCar()
    val density = LocalDensity.current
    // A little space between one song and the next as they slide.
    val gap = with(density) { 24.dp.toPx() }
    // How fast a flick must be to carry over, short of the halfway mark.
    val flick = with(density) { 500.dp.toPx() }
    val scope = rememberCoroutineScope()
    val tracker = remember { androidx.compose.ui.input.pointer.util.VelocityTracker() }
    // How far the song has slid; right is positive. Plain state, set at
    // once as the finger moves and read only where it is drawn, so a slide
    // never recomposes the island frame by frame.
    var pull by remember { mutableFloatStateOf(0f) }
    // The slide's animation running, if one is: a new touch stops it.
    var motion by remember { mutableStateOf<Job?>(null) }
    fun glide(to: Float, spec: AnimationSpec<Float>, then: suspend () -> Unit = {}) {
        motion?.cancel()
        motion = scope.launch {
            animate(pull, to, animationSpec = spec) { value, _ -> pull = value }
            then()
        }
    }
    var width by remember { mutableFloatStateOf(0f) }
    val span = width + gap

    // The songs either side, as the player's queue has them.
    val count = now.count
    val next = when {
        !now.canMove -> null
        now.index + 1 < count -> now.index + 1
        now.repeat == Player.REPEAT_MODE_ALL && count > 1 -> 0
        else -> null
    }
    // The songs either side, from the core: the player's playlist leaves
    // out the songs already played, and a Tonearm Connect remote's queue
    // starts at the song playing, so the one before comes from the core
    // (from the device that plays, for a remote).
    val core = LocalContext.current.tonearmCore
    val before = remember(now.id, now.queueVersion) { runCatching { core.songBefore() }.getOrNull() }
    val previous = if (before != null && now.canMove) now.index - 1 else null
    fun songAt(index: Int?): uniffi.tonearm_android.Song? = when {
        index == null -> null
        index == previous -> before
        else -> runCatching { core.queue().getOrNull(index) }.getOrNull()
    }
    val hasNext by rememberUpdatedState(next != null)
    val previousIndex by rememberUpdatedState(previous)
    val spanNow by rememberUpdatedState(span)
    val playingId by rememberUpdatedState(now.id)

    // Let go over to a song: which way the queue is moving, until it has.
    // +1 to the next (the song slid left), -1 to the one before.
    var pending by remember { mutableIntStateOf(0) }
    // The song let go from, to know when the player has moved off it.
    var leaving by remember { mutableStateOf<String?>(null) }
    // The song slid in when let go, held while the player moves to it.
    var heldComing by remember { mutableStateOf<uniffi.tonearm_android.Song?>(null) }
    // Once the player is on the song slid to, the slide is measured from it
    // rather than from the song let go of: this shift, the same frame the
    // song changes, so the new song never shows for a frame at the old
    // one's place (the flicker on letting go).
    val shift = if (pending != 0 && now.id != leaving) pending * span else 0f
    LaunchedEffect(now.id) {
        if (pending == 0 || now.id == leaving) return@LaunchedEffect
        // Folded into the slide itself, and it settles into place. The
        // island's own scope runs it, not this effect's, which another
        // change to the song would cancel halfway, leaving it stuck there.
        motion?.cancel()
        pull += pending * spanNow
        pending = 0
        glide(0f, spring(dampingRatio = 1f, stiffness = 600f))
    }
    // Which way it is slid, to show the song on that side: this changes
    // only as it crosses the middle, not every frame.
    val side by remember(shift) { derivedStateOf { kotlin.math.sign(pull + shift).toInt() } }

    val line = miniLine(now, cast, output, car)
    Column(
        modifier
            .fillMaxWidth()
            .clip(Tonearm.tileShape)
            .background(Tonearm.island)
            .pointerInput(controller) {
                detectHorizontalDragGestures(
                    onDragStart = { tracker.resetTracking(); motion?.cancel() },
                    onHorizontalDrag = { change, amount ->
                        change.consume()
                        tracker.addPosition(change.uptimeMillis, change.position)
                        val towards = pull + amount
                        val open = if (towards < 0f) hasNext else previousIndex != null
                        // No song that way: it only gives a little.
                        pull += if (open) amount else amount * 0.25f
                    },
                    onDragEnd = {
                        val moved = pull
                        val speed = tracker.calculateVelocity().x
                        val half = spanNow * 0.4f
                        val toNext = hasNext && (moved < -half || (speed < -flick && moved < 0f))
                        val back = previousIndex
                        val toPrevious = back != null && (moved > half || (speed > flick && moved > 0f))
                        if (toNext || toPrevious) {
                            // The song changes once the slide is over, not
                            // as it starts: the change's work (the session,
                            // the queue, the screens) then lands on a still
                            // frame instead of stuttering the slide.
                            glide(if (toNext) -spanNow else spanNow, tween(200)) {
                                pending = if (toNext) 1 else -1
                                leaving = playingId
                                if (toNext) controller.seekToNext()
                                // Straight to the song before, not a restart
                                // of this one, as Previous gives past three
                                // seconds (a remote's device too).
                                else scope.launch(Dispatchers.IO) { runCatching { core.back() } }
                                // The queue never moved (the end of it, say):
                                // back it comes.
                                delay(2500)
                                if (pending != 0) {
                                    pending = 0
                                    glide(0f, spring(dampingRatio = 0.85f, stiffness = 600f))
                                }
                            }
                        } else {
                            glide(0f, spring(dampingRatio = 0.85f, stiffness = 600f))
                        }
                    },
                    onDragCancel = { glide(0f, spring(dampingRatio = 0.85f, stiffness = 600f)) },
                )
            }
            .clickable(onClick = onOpen),
    ) {
        Row(Modifier.padding(top = 10.dp, bottom = 10.dp, end = 6.dp), verticalAlignment = Alignment.CenterVertically) {
            // As Spotify's: the cover stays put and fades into the coming
            // song's, the title and artist slide, and where it plays stays.
            // The song on the side it is slid to, looked up only as the side
            // changes.
            val comingIndex = (if (side < 0) next else if (side > 0) previous else null)?.takeIf { it != now.index }
            val looked = remember(comingIndex, count, now.queueVersion, before) { songAt(comingIndex) }
            // Let go, the song slid in stays until the player is on it: the
            // core moves first (a remote's skip shows at once), so for a
            // moment the songs either side are the new song's while the
            // player still plays the old one, and the one slid in would
            // be swapped for another or none, flashing blank.
            val waiting = pending != 0 && now.id == leaving
            val coming = if (waiting) heldComing ?: looked else looked
            SideEffect { if (!waiting) heldComing = looked }
            // Each song drawn under its own key, its video id (a remote's
            // place in the queue is always 0): as the song changes, the
            // cover and words that slid in carry on as the song playing,
            // rather than the playing song's being handed the new one to
            // load, which flashed the old one back first. `at` is which way
            // it lies: 0 playing, -1 coming from the right (the next), 1 from
            // the left (the one before).
            val shown = buildList {
                add(Triple(now.id ?: "", now.meta, 0))
                if (coming != null && coming.videoId != now.id) {
                    add(Triple(coming.videoId, TonearmPlayer.mediaItem(coming).mediaMetadata, side))
                }
            }
            Box(Modifier.padding(start = 10.dp).size(44.dp)) {
                for ((index, meta, at) in shown) key(index) {
                    Box(Modifier.graphicsLayer { fade(pull + shift, span).let { alpha = if (at == 0) 1f - it else it } }) {
                        Art(ArtProvider.source(meta?.artworkUri), 44.dp)
                    }
                }
            }
            Column(Modifier.weight(1f).padding(start = 12.dp, end = 4.dp)) {
                // The words slide within their own space, under nothing.
                Box(Modifier.fillMaxWidth().clipToBounds().onSizeChanged { width = it.width.toFloat() }) {
                    val joined = line != null
                    for ((index, meta, at) in shown) key(index) {
                        val from = when (at) { 0 -> 0f; -1 -> span; else -> -span }
                        MiniWords(meta, joined, Modifier.offset { IntOffset((pull + shift + from).roundToInt(), 0) })
                    }
                }
                line?.invoke()
            }
            // Devices: where it plays, as Now Playing's cast button.
            Box(
                Modifier.size(44.dp).clip(Tonearm.iconShape).clickable(onClick = onDevices),
                contentAlignment = Alignment.Center,
            ) {
                val away = now.connect || (cast != null && (cast.active >= 0 || cast.connecting))
                // A little larger than the play button beside it, as Spotify's pair.
                DeviceIcon(DeviceKind.playing(cast, connect, output), if (away) IconTone.On else IconTone.Strong)
            }
            // Add to playlist, as tall as the device icon, as Spotify's.
            Box(
                Modifier.size(44.dp).clip(Tonearm.iconShape).clickable(onClick = onSave),
                contentAlignment = Alignment.Center,
            ) {
                SaveCircle(saved)
            }
            // As tall as Spotify's play button.
            IconButton(if (now.playing) Icons.pause else Icons.play, enabled = now.canPause) {
                if (now.playing) controller.pause() else controller.play()
            }
        }
        // The progress line along the island's foot.
        ProgressLine(now)
    }
}

/** The thin progress line along a player strip's foot. The position is
 *  read only as it draws, so its every tick redraws the line alone. */
@Composable
fun ProgressLine(now: NowPlaying) {
    // The song's audio on its way: Now Playing's seek bar's sweep, in the
    // line's own place. Only once it has taken a moment, so a song found
    // at once doesn't flash.
    var waiting by remember { mutableStateOf(false) }
    LaunchedEffect(now.loading) {
        if (now.loading) delay(LOADING_AFTER_MS)
        waiting = now.loading
    }
    Box(Modifier.fillMaxWidth().height(2.dp).background(Tonearm.line)) {
        if (waiting) {
            LoadingSweep()
        } else {
            Box(
                Modifier.fillMaxSize().drawBehind {
                    val progress = if (now.duration > 0) (now.position.toFloat() / now.duration).coerceIn(0f, 1f) else 0f
                    drawRect(Tonearm.text, size = androidx.compose.ui.geometry.Size(size.width * progress, size.height))
                },
            )
        }
    }
}

/** How far the cover has faded into the coming song's, 0 to 1, as the
 *  words slide across. */
private fun fade(drag: Float, span: Float): Float =
    if (span <= 0f) 0f else (kotlin.math.abs(drag) / span).coerceIn(0f, 1f)

/** A song's words in the mini player: the title over the artist, as
 *  Spotify's; `joined`, with a line under them to show (where it plays, a
 *  Party), "title • artist" on one line instead. Too long to fit, a line
 *  scrolls, as Now Playing's title does. */
@Composable
private fun MiniWords(meta: MediaMetadata?, joined: Boolean, modifier: Modifier = Modifier) {
    Column(modifier.fillMaxWidth()) {
        val title = meta?.title?.toString().orEmpty()
        val artist = meta?.artist?.toString().orEmpty()
        val titleStyle = TextStyle(
            color = Tonearm.text, fontFamily = Tonearm.font, fontWeight = FontWeight.SemiBold,
            fontSize = 15.sp, lineHeight = 18.sp,
        )
        if (!joined) {
            Marquee(title, titleStyle)
            if (artist.isNotEmpty()) {
                Marquee(artist, TextStyle(color = Tonearm.dim, fontFamily = Tonearm.font, fontSize = 13.sp, lineHeight = 17.sp))
            }
            return@Column
        }
        Marquee(
            buildAnnotatedString {
                append(title)
                if (artist.isNotEmpty()) {
                    withStyle(SpanStyle(color = Tonearm.dim, fontWeight = FontWeight.Normal)) { append(" • $artist") }
                }
            },
            titleStyle,
        )
    }
}

/**
 * The mini player's second line, when it has one: why the song failed, the
 * Party or Tonearm Connect device it plays on, the Cast device, the car on
 * Android Auto, or the headphones the phone plays through, by name. Nothing
 * for the phone's own speaker.
 */
private fun miniLine(
    now: NowPlaying,
    cast: uniffi.tonearm_android.CastState?,
    output: OutputDevice?,
    car: String?,

): (@Composable () -> Unit)? {
    val casting = cast?.devices?.getOrNull(cast.active)?.takeIf { cast.active >= 0 }
    return when {
        now.error != null -> { { Dim(now.error, 13.sp) } }
        now.party.isNotEmpty() -> { { DeviceText(now.party) } }
        casting != null -> {
            {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    DeviceIcon(DeviceKind.of(casting.kind), IconTone.On, IconRole.Mark, weight = 2f)
                    Spacer(Modifier.width(6.dp))
                    DeviceText((if (cast.connecting) "Connecting to " else "") + casting.name)
                }
            }
        }
        // On Android Auto, the car it plays in, as Spotify shows it.
        car != null -> {
            {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Image(
                        painterResource(R.drawable.ic_android_auto),
                        null, Modifier.size(13.dp), colorFilter = ColorFilter.tint(Tonearm.accent),
                    )
                    Spacer(Modifier.width(6.dp))
                    DeviceText(car)
                }
            }
        }
        output != null -> {
            {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    DeviceIcon(DeviceKind.HEADPHONES, IconTone.On, IconRole.Mark, weight = 2f)
                    Spacer(Modifier.width(6.dp))
                    DeviceText(output.name)
                }
            }
        }
        else -> null
    }
}

/** Where it plays, under the song: in the accent, but lighter and a touch
 *  smaller than the title, so it reads as a note and the song comes first. */
@Composable
private fun DeviceText(text: String) {
    Title(text, size = 12.5.sp, color = Tonearm.accent, weight = FontWeight.Medium)
}

/** The queue sheet's second line: the artist, or for a guest in a Party
 *  "In Eli's Party" in the accent, as casting names the device. */
@Composable
fun PlayerLine(now: NowPlaying) {
    when {
        now.error != null -> Dim(now.error, 13.sp)
        now.party.isNotEmpty() -> Title(now.party, size = 13.sp, color = Tonearm.accent)
        else -> Dim(now.meta?.artist?.toString() ?: "", 13.sp)
    }
}

@Composable
fun IconButton(glyph: String, role: IconRole = IconRole.Control, enabled: Boolean = true, onClick: () -> Unit) {
    Box(
        Modifier.size((role.size * 1.5f).coerceAtLeast(44.dp)).clip(Tonearm.iconShape).clickable(enabled, onClick = onClick),
        contentAlignment = Alignment.Center,
    ) {
        Icon(glyph, role = role, tone = if (enabled) IconTone.Strong else IconTone.Off, filled = true)
    }
}
