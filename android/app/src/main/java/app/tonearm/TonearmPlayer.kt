package app.tonearm

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.media.AudioAttributes
import android.media.AudioFocusRequest
import android.media.AudioManager
import android.os.Handler
import android.os.Looper
import androidx.core.content.ContextCompat
import androidx.media3.common.C
import androidx.media3.common.DeviceInfo
import androidx.media3.common.MediaItem
import androidx.media3.common.MediaMetadata
import androidx.media3.common.PlaybackException
import android.os.SystemClock
import androidx.media3.common.Player
import androidx.media3.common.SimpleBasePlayer
import androidx.media3.common.util.UnstableApi
import com.google.common.util.concurrent.Futures
import com.google.common.util.concurrent.ListenableFuture
import com.google.common.util.concurrent.MoreExecutors
import java.util.concurrent.Executors
import uniffi.tonearm_android.PlayState
import uniffi.tonearm_android.Playback
import uniffi.tonearm_android.RepeatMode
import uniffi.tonearm_android.Song
import uniffi.tonearm_android.Tonearm

/**
 * The Rust engine as a Media3 player. Android's media system (the
 * notification, the lock screen, headphone and Bluetooth buttons, Android
 * Auto, the output switcher) drives it like any other player, and every
 * button goes to the core, which decides what plays.
 *
 * The core keeps its own state. This reads it a few times a second and
 * tells Media3 when it changed. It also does what a phone player owes the
 * rest of the phone: it gives way to calls and other apps (audio focus) and
 * pauses when headphones are unplugged.
 */
@UnstableApi
class TonearmPlayer(private val context: Context, private val core: Tonearm) :
    SimpleBasePlayer(Looper.getMainLooper()) {

    /** Calls into the core that can reach the network run here, in order. */
    private val worker = MoreExecutors.listeningDecorator(Executors.newSingleThreadExecutor())
    /** Next, previous and jumps run here, each on its own thread, so a run of
     *  skips never waits for each song to load before the next one counts.
     *  The core lets the newest request win. */
    private val skips = Executors.newCachedThreadPool()
    private val handler = Handler(Looper.getMainLooper())
    private val audio = context.getSystemService(AudioManager::class.java)

    private var playback: Playback = core.playback()
    private var queue: List<Song> = core.queue()
    /** The place Media3 was last given, when (elapsedRealtime), and whether
     *  it runs on from there: what its controllers show now. */
    private var toldMs = 0L
    private var toldAt = SystemClock.elapsedRealtime()
    private var toldPlaying = false
    /** A jump `refresh` saw, for the next state to carry as a seek. */
    private var jumpTo: Long? = null
    /** Held while we play, so other apps and calls know to ask. */
    private var hasFocus = false
    /** Paused for a call or another app's sound, to carry on after. */
    private var pausedForFocus = false

    private val poll = object : Runnable {
        override fun run() {
            refresh()
            handler.postDelayed(this, 300)
        }
    }

    init {
        handler.post(poll)
    }

    /** Reads the core, and tells Media3 only when something it shows moved. */
    private fun refresh() {
        val now = core.playback()
        val before = playback
        val songBefore = queue.getOrNull(before.index.toInt())?.videoId
        playback = now
        // The version moves on every skip too, with the songs the same:
        // then the list kept, so its items are not all built again.
        if (now.version != before.version) queue = core.queue().takeIf { it != queue } ?: queue
        // A guest in a Party is a remote: the host's phone plays, so this
        // one holds no audio focus and never pauses for calls or unplugged
        // headphones (that would pause the whole Party). A guest who chose
        // to listen here plays too, so it holds focus like any player, but a
        // call only silences this phone.
        val remote = remote()
        if (remote && (hasFocus || pausedForFocus)) abandonFocus()
        // Songs also start from the app's own screens, straight through
        // the core. Whoever started it, playing means holding focus.
        if (!remote && now.state == PlayState.PLAYING && !hasFocus && !focus()) {
            pauseHere()
        }
        // A jump in place the phone didn't ask for: a seek on the device it
        // is a remote for, or the host's in a Party. Media3's controllers run
        // their own clock from the last state, so they hear of it only as a
        // discontinuity. The same song started again from a list counts too:
        // the queue changes then, but the song playing doesn't. Measured
        // against what Media3 was last told, so slips the core waits out (a
        // stream buffering while it still counts as playing) are caught
        // too, rather than adding up into lyrics a second ahead.
        val read = SystemClock.elapsedRealtime()
        val expected = toldMs + if (toldPlaying) read - toldAt else 0L
        val sameSong = songBefore != null && queue.getOrNull(now.index.toInt())?.videoId == songBefore
        val jumped = sameSong && now.state != PlayState.LOADING &&
            kotlin.math.abs(now.positionMs.toLong() - expected) > 300
        if (jumped) jumpTo = now.positionMs.toLong()
        if (jumped || now.state != before.state || now.version != before.version ||
            now.durationMs != before.durationMs || now.repeat != before.repeat ||
            now.error != before.error || now.party != before.party || now.canMove != before.canMove
        ) {
            toldMs = now.positionMs.toLong()
            toldAt = read
            toldPlaying = now.state == PlayState.PLAYING
            invalidateState()
        }
        noisy(!remote && (now.state == PlayState.PLAYING || pausedForFocus))
        // The phone's volume keys move the device's volume while casting,
        // and the active device's while a Tonearm Connect remote for a
        // computer (a phone keeps its volume to itself). A watch's volume
        // controls go through the same media session.
        val casting = core.casting()
        CarLag.elsewhere = casting || remote
        // For a Tonearm Connect remote's lyrics: when this phone's sound is heard.
        core.connectHeardLatency(CarLag.ms().toUInt())
        val connectLevel = if (casting) null else core.connectRemoteVolume()
        connectVolume = connectLevel != null
        val on = casting || connectVolume
        val level = if (casting) core.castState().volume else connectLevel ?: castLevel
        if (on != castOn || (on && volumeStep(level) != volumeStep(castLevel))) {
            castOn = on
            castLevel = level
            invalidateState()
        }
    }

    /** A guest in a Party who hears it on the host's phone alone: nothing
     *  plays on this one. */
    private fun remote() = playback.party.isNotEmpty() && !core.partyListeningHere()

    /** Pauses what plays on this phone: for a guest listening here, only
     *  this phone's sound, never the host's. */
    private fun pauseHere() {
        if (core.partyListeningHere()) core.partyMute(true) else core.giveWay()
    }

    private fun resumeHere() {
        if (core.partyListeningHere()) core.partyMute(false) else core.resume()
    }

    /** Whether the music plays on another device (a Cast device, or the
     *  computer this phone is a Tonearm Connect remote for), and its
     *  volume, 0 to 1. */
    private var castOn = false
    private var castLevel = 0f
    /** The other device is the Tonearm Connect one, not a Cast device. */
    private var connectVolume = false

    private fun volumeStep(level: Float) = Math.round(level * VOLUME_STEPS)

    /** Sets the device's volume off the main thread, and shows it at once. */
    private fun setCastVolume(level: Float): ListenableFuture<*> {
        val clamped = level.coerceIn(0f, 1f)
        castLevel = clamped
        val connect = connectVolume
        return work { if (connect) core.connectVolume(clamped) else core.castVolume(clamped) }
    }

    override fun getState(): State {
        val p = playback
        val commands = Player.Commands.Builder()
            .addAll(
                COMMAND_PLAY_PAUSE, COMMAND_STOP,
                COMMAND_SET_MEDIA_ITEM, COMMAND_CHANGE_MEDIA_ITEMS,
                COMMAND_GET_CURRENT_MEDIA_ITEM, COMMAND_GET_TIMELINE, COMMAND_GET_METADATA,
                COMMAND_SET_REPEAT_MODE, COMMAND_RELEASE,
            )
            .apply {
                // Left out, the notification, the car and the watch drop their
                // buttons for them.
                if (p.canMove) {
                    addAll(
                        COMMAND_SEEK_IN_CURRENT_MEDIA_ITEM, COMMAND_SEEK_TO_MEDIA_ITEM,
                        COMMAND_SEEK_TO_NEXT, COMMAND_SEEK_TO_NEXT_MEDIA_ITEM,
                        COMMAND_SEEK_TO_PREVIOUS, COMMAND_SEEK_TO_PREVIOUS_MEDIA_ITEM,
                    )
                }
                if (castOn) {
                    addAll(
                        COMMAND_GET_DEVICE_VOLUME, COMMAND_SET_DEVICE_VOLUME_WITH_FLAGS,
                        COMMAND_ADJUST_DEVICE_VOLUME_WITH_FLAGS,
                    )
                }
            }
            .build()
        val state = when (p.state) {
            PlayState.LOADING -> STATE_BUFFERING
            PlayState.PLAYING, PlayState.PAUSED -> STATE_READY
            PlayState.ENDED -> STATE_ENDED
            PlayState.FAILED -> STATE_IDLE
            PlayState.IDLE -> if (queue.isEmpty()) STATE_IDLE else STATE_ENDED
        }
        val playlist = playlist(p)
        val builder = State.Builder()
            .setAvailableCommands(commands)
            .setPlaylist(playlist)
            .setPlaybackState(state)
            .setPlayWhenReady(
                p.state == PlayState.PLAYING || p.state == PlayState.LOADING,
                PLAY_WHEN_READY_CHANGE_REASON_USER_REQUEST,
            )
            .setRepeatMode(
                when (p.repeat) {
                    RepeatMode.OFF -> REPEAT_MODE_OFF
                    RepeatMode.ALL -> REPEAT_MODE_ALL
                    RepeatMode.ONE -> REPEAT_MODE_ONE
                },
            )
            .setContentPositionMs { core.playback().positionMs.toLong() }
        jumpTo?.let {
            builder.setPositionDiscontinuity(DISCONTINUITY_REASON_SEEK, it)
            jumpTo = null
        }
        // The playlist starts at the song playing.
        if (queue.isNotEmpty()) builder.setCurrentMediaItemIndex(0)
        // Casting is a remote playback: Android then sends the volume keys
        // here, and shows the device's volume in its own slider.
        if (castOn) {
            builder
                .setDeviceInfo(
                    DeviceInfo.Builder(DeviceInfo.PLAYBACK_TYPE_REMOTE)
                        .setMinVolume(0)
                        .setMaxVolume(VOLUME_STEPS)
                        // A Tonearm Connect device: its routing session
                        // (ConnectRoutes), so the phone's media controls
                        // name it instead of "Other device".
                        .apply { if (connectVolume) setRoutingControllerId(ConnectRoutes.sessionId(context)) }
                        .build(),
                )
                .setDeviceVolume(volumeStep(castLevel))
        }
        // A song that fails just stops here. Its error is shown inside the
        // app from the core: handed to Media3, Android pops it up as well.
        return builder.build()
    }

    /** The playlist Media3 shows (Android Auto's queue, the watch): the song
     *  playing and the songs after it, as Spotify's queue shows, never the
     *  ones already played. Each item carries its place in the whole queue
     *  (see [PLACE]), which the app's own screens and seeks go by.
     *
     *  Items are kept, by place, while their song is the same: the car
     *  draws its queue again from the top whenever the list it is given
     *  differs, so a list built afresh with the same songs (the core's
     *  queue read again) must come out equal. Built new, items also held up
     *  the main thread just as the mini player slides. */
    private var items: List<MediaItemData> = emptyList()
    private var itemsOf: List<Song>? = null
    private var itemsAt = -1
    private var itemsLength = 0uL
    /** Each place's item as last made: its song, the length it carries (0
     *  for all but the song playing) and the item. */
    private var made: Map<Int, Triple<Song, ULong, MediaItemData>> = emptyMap()

    private fun item(i: Int, song: Song, durationMs: ULong): MediaItemData {
        val item = MediaItemData.Builder(song.videoId + "#" + i).setMediaItem(mediaItem(song, i))
        if (durationMs > 0u) item.setDurationUs(durationMs.toLong() * 1000)
        return item.build()
    }

    /** Where in the whole queue the playlist starts: the song playing. */
    private var playlistStart = 0

    private fun playlist(p: Playback): List<MediaItemData> {
        val at = p.index.toInt().coerceIn(0, (queue.size - 1).coerceAtLeast(0))
        val length = p.durationMs
        if (itemsOf === queue && at == itemsAt && length == itemsLength) return items
        val kept = made
        val fresh = HashMap<Int, Triple<Song, ULong, MediaItemData>>()
        items = (at until queue.size).map { i ->
            val song = queue[i]
            val wanted = if (i == at) length else 0u
            val item = kept[i]?.takeIf { it.first == song && it.second == wanted }?.third ?: item(i, song, wanted)
            fresh[i] = Triple(song, wanted, item)
            item
        }
        made = fresh
        itemsOf = queue
        itemsAt = at
        itemsLength = length
        playlistStart = at
        return items
    }

    override fun handleSetPlayWhenReady(playWhenReady: Boolean): ListenableFuture<*> {
        pausedForFocus = false
        if (playWhenReady) {
            if (remote() || focus()) core.resume()
        } else {
            core.pause()
        }
        return later { refresh() }
    }

    /** The queue Android Auto's pick was worked out to, set just before
     *  Media3 hands its items here. */
    @Volatile
    var pending: List<Song>? = null

    /** Set when the car picked a Party action or to carry on: the items
     *  coming are the queue as it already is, so nothing changes. */
    @Volatile
    var keepQueue = false

    override fun handleSetMediaItems(
        mediaItems: MutableList<MediaItem>,
        startIndex: Int,
        startPositionMs: Long,
    ): ListenableFuture<*> {
        if (keepQueue) {
            keepQueue = false
            return com.google.common.util.concurrent.Futures.immediateVoidFuture()
        }
        // A queue built for a pick in the car comes whole, with every
        // song's details; the media items carry only some of them.
        val built = pending?.takeIf { it.map(Song::videoId) == mediaItems.map { m -> m.mediaId } }
        pending = null
        val songs = built ?: mediaItems.map(::song)
        val start = if (startIndex == C.INDEX_UNSET) 0 else startIndex
        // Media3's resumption (a headset's Play, the system's controls)
        // hands back the queue as it already is: carry on with it. Starting
        // it over shuffled it again and, while controlling another device,
        // sent that device a new list.
        if (built == null && start == playback.index.toInt()) {
            val ids = runCatching { core.queue().map(Song::videoId) }.getOrNull()
            if (ids == mediaItems.map { it.mediaId }) {
                return com.google.common.util.concurrent.Futures.immediateVoidFuture()
            }
        }
        if (!remote()) focus()
        return work { core.setQueue(songs, start.toUInt()) }
    }

    override fun handleSeek(mediaItemIndex: Int, positionMs: Long, seekCommand: Int): ListenableFuture<*> {
        val current = playback.index.toInt()
        // The playlist starts at the song playing: its places are counted from there.
        val target = if (mediaItemIndex == C.INDEX_UNSET) C.INDEX_UNSET else playlistStart + mediaItemIndex
        return when (seekCommand) {
            // The core keeps the desktop's rules for next and previous.
            COMMAND_SEEK_TO_NEXT, COMMAND_SEEK_TO_NEXT_MEDIA_ITEM -> skip { core.next() }
            COMMAND_SEEK_TO_PREVIOUS, COMMAND_SEEK_TO_PREVIOUS_MEDIA_ITEM -> skip { core.previous() }
            else -> if (target != current && target != C.INDEX_UNSET) {
                skip { core.skipTo(target.toUInt()) }
            } else {
                core.seek(positionMs.coerceAtLeast(0) / 1000f)
                later { refresh() }
            }
        }
    }

    override fun handleSetRepeatMode(repeatMode: Int): ListenableFuture<*> {
        core.setRepeat(
            when (repeatMode) {
                REPEAT_MODE_ALL -> RepeatMode.ALL
                REPEAT_MODE_ONE -> RepeatMode.ONE
                else -> RepeatMode.OFF
            },
        )
        return later { refresh() }
    }

    override fun handleSetDeviceVolume(deviceVolume: Int, flags: Int): ListenableFuture<*> =
        setCastVolume(deviceVolume.toFloat() / VOLUME_STEPS)

    override fun handleIncreaseDeviceVolume(flags: Int): ListenableFuture<*> =
        setCastVolume((volumeStep(castLevel) + 1).toFloat() / VOLUME_STEPS)

    override fun handleDecreaseDeviceVolume(flags: Int): ListenableFuture<*> =
        setCastVolume((volumeStep(castLevel) - 1).toFloat() / VOLUME_STEPS)

    override fun handleStop(): ListenableFuture<*> {
        core.pause()
        return later { refresh() }
    }

    override fun handleRelease(): ListenableFuture<*> {
        handler.removeCallbacks(poll)
        core.pause()
        noisy(false)
        abandonFocus()
        worker.shutdown()
        skips.shutdown()
        return Futures.immediateVoidFuture()
    }

    /** Runs a core call that can block on the worker, then reads the core. */
    private fun work(call: () -> Unit): ListenableFuture<*> = run(worker, call)

    /**
     * Runs `call` on `executor`, done only once the core has been read again
     * here on the main thread. Done before that, Media3 asked for the state
     * at once and was handed the last reading: a skip to a cached song
     * (done in a few milliseconds) showed the old song again for a moment.
     */
    private fun run(executor: java.util.concurrent.Executor, call: () -> Unit): ListenableFuture<*> {
        val done = com.google.common.util.concurrent.SettableFuture.create<Unit>()
        executor.execute {
            try {
                call()
            } catch (e: Exception) {
                // The core keeps the reason, which shows as the player's error.
            }
            handler.post {
                refresh()
                done.set(Unit)
            }
        }
        return done
    }

    /** Like [work], but never queued behind another call: the core moves the
     *  queue at once and only the newest song's stream is used. */
    private fun skip(call: () -> Unit): ListenableFuture<*> {
        // A remote (a Party guest, a Tonearm Connect remote) only sends the
        // skip: its view keeps the old song until the other device answers.
        // Done at once, Media3 dropped its guess for that view, so the old
        // song flashed back between the new one and the answer. Held until
        // the view moves on instead, or a few seconds.
        val away = playback.party.isNotEmpty()
        val before = if (away) runCatching { core.nowPlaying()?.videoId }.getOrNull() else null
        return run(skips) {
            call()
            if (away) {
                val until = System.nanoTime() + 3_000_000_000L
                while (System.nanoTime() < until && core.nowPlaying()?.videoId == before) Thread.sleep(50)
            }
        }
    }

    private fun later(call: () -> Unit): ListenableFuture<*> {
        call()
        return Futures.immediateVoidFuture()
    }

    // ---------------------------------------------------------- audio focus

    private val focusListener = AudioManager.OnAudioFocusChangeListener { change ->
        if (remote()) return@OnAudioFocusChangeListener
        when (change) {
            AudioManager.AUDIOFOCUS_LOSS -> {
                // Another app is playing now. Stay paused.
                pausedForFocus = false
                hasFocus = false
                pauseHere()
            }
            AudioManager.AUDIOFOCUS_LOSS_TRANSIENT -> {
                // A call, or a voice note. Carry on after.
                hasFocus = false
                if (core.partyListeningHere()) {
                    // Also while the host is paused: their next play would
                    // sound over the other app.
                    if (core.partyMute(true)) pausedForFocus = true
                } else if (playback.state == PlayState.PLAYING || playback.state == PlayState.LOADING) {
                    pausedForFocus = true
                    pauseHere()
                }
            }
            AudioManager.AUDIOFOCUS_GAIN -> {
                hasFocus = true
                if (pausedForFocus) {
                    pausedForFocus = false
                    resumeHere()
                }
            }
            // Navigation prompts and the like: Android lowers the volume
            // itself while they speak.
        }
        refresh()
    }

    private val focusRequest = AudioFocusRequest.Builder(AudioManager.AUDIOFOCUS_GAIN)
        .setAudioAttributes(
            AudioAttributes.Builder()
                .setUsage(AudioAttributes.USAGE_MEDIA)
                .setContentType(AudioAttributes.CONTENT_TYPE_MUSIC)
                .build(),
        )
        .setOnAudioFocusChangeListener(focusListener, handler)
        .setWillPauseWhenDucked(false)
        .build()

    /** Asks to be the app playing. False during a phone call. */
    private fun focus(): Boolean {
        hasFocus = audio.requestAudioFocus(focusRequest) != AudioManager.AUDIOFOCUS_REQUEST_FAILED
        return hasFocus
    }

    private fun abandonFocus() {
        audio.abandonAudioFocusRequest(focusRequest)
        hasFocus = false
        pausedForFocus = false
    }

    // ------------------------------------------------ headphones unplugged

    private val unplugged = object : BroadcastReceiver() {
        override fun onReceive(context: Context, intent: Intent) {
            // Headphones out or Bluetooth gone: never on to the speaker,
            // nor once the app we are paused for is done.
            pausedForFocus = false
            pauseHere()
            refresh()
        }
    }
    private var listening = false

    /** Listens for headphones going while something plays, or is to carry on
     *  after another app, and only then. */
    private fun noisy(on: Boolean) {
        if (on == listening) return
        listening = on
        if (on) {
            ContextCompat.registerReceiver(
                context, unplugged,
                IntentFilter(AudioManager.ACTION_AUDIO_BECOMING_NOISY),
                ContextCompat.RECEIVER_NOT_EXPORTED,
            )
        } else {
            context.unregisterReceiver(unplugged)
        }
    }

    companion object {
        /** The device's volume as Android's keys see it: 0 to 20. */
        private const val VOLUME_STEPS = 20

        /** A playlist item's place in the whole queue, in its metadata's
         *  extras: the playlist leaves out the songs already played. */
        const val PLACE = "tonearm.place"

        /** The place in the whole queue of the controller's current item. */
        fun placeOf(item: MediaItem?): Int = item?.mediaMetadata?.extras?.getInt(PLACE, -1) ?: -1

        fun mediaItem(song: Song, place: Int = -1): MediaItem = MediaItem.Builder()
            .setMediaId(song.videoId)
            .setMediaMetadata(
                MediaMetadata.Builder()
                    .setExtras(if (place >= 0) android.os.Bundle().apply { putInt(PLACE, place) } else null)
                    .setTitle(song.title)
                    .setArtist(song.artist)
                    .setAlbumTitle(song.album.ifEmpty { null })
                    // Through the cover provider: Android Auto and a Galaxy
                    // Watch can't fetch a web link, so they showed no cover.
                    .setArtworkUri(ArtProvider.uri(song.cover))
                    .setIsPlayable(true)
                    .setIsBrowsable(false)
                    .build(),
            )
            .build()

        fun song(item: MediaItem): Song {
            val meta = item.mediaMetadata
            return Song(
                videoId = item.mediaId,
                title = meta.title?.toString() ?: "",
                artist = meta.artist?.toString() ?: "",
                album = meta.albumTitle?.toString() ?: "",
                cover = ArtProvider.source(meta.artworkUri) ?: "",
                duration = "",
                artists = emptyList(),
                albumId = null,
            )
        }
    }
}
