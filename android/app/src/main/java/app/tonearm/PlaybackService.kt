package app.tonearm

import android.app.NotificationChannel
import android.app.NotificationManager
import android.content.pm.ServiceInfo
import android.os.Build
import androidx.core.app.NotificationCompat
import androidx.core.app.ServiceCompat
import android.app.PendingIntent
import android.content.Intent
import android.media.AudioDeviceCallback
import android.media.AudioDeviceInfo
import android.media.AudioManager
import android.os.Handler
import android.os.Looper
import androidx.media3.common.C
import androidx.media3.common.MediaItem
import androidx.media3.common.util.UnstableApi
import androidx.media3.session.DefaultMediaNotificationProvider
import android.os.Bundle
import androidx.media3.session.LibraryResult
import androidx.media3.session.MediaLibraryService
import androidx.media3.session.MediaLibraryService.LibraryParams
import androidx.media3.session.MediaLibraryService.MediaLibrarySession
import androidx.media3.session.MediaSession
import androidx.media3.session.MediaConstants
import androidx.media3.session.SessionCommand
import androidx.media3.session.SessionError
import androidx.media3.session.SessionResult
import com.google.common.util.concurrent.ListeningExecutorService
import com.google.common.collect.ImmutableList
import com.google.common.util.concurrent.Futures
import com.google.common.util.concurrent.ListenableFuture
import com.google.common.util.concurrent.MoreExecutors
import java.util.concurrent.Executors
import uniffi.tonearm_android.Tonearm

/**
 * Keeps the music going with the app closed or the screen off, and puts it
 * where Android shows media: the notification, the lock screen, Bluetooth
 * and headphone buttons, Android Auto and watches. Media3 starts it in the
 * foreground while something plays.
 */
@UnstableApi
class PlaybackService : MediaLibraryService() {
    private var session: MediaLibrarySession? = null
    private var devices: AudioDeviceCallback? = null
    private var controls: CarControls? = null
    /** Tonearm's route request, while the player lives (ConnectRouting). */
    private var routes: Any? = null
    private var party: (() -> Unit)? = null
    private var screenOn: android.content.BroadcastReceiver? = null

    override fun onCreate() {
        super.onCreate()
        val core = tonearmCore
        // Tapping the notification opens the app.
        val open = PendingIntent.getActivity(
            this, 0,
            Intent(this, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP),
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
        )
        // Tonearm Connect's devices as media routes, named in the phone's
        // media controls (ConnectRouting).
        routes = ConnectRouting.watch(this)
        val player = TonearmPlayer(this, core)
        val work = MoreExecutors.listeningDecorator(Executors.newFixedThreadPool(2))
        val car = CarControls(core, work)
        controls = car
        // The cover as a picture, not a link, for a Galaxy Watch (CoverPlayer).
        val shown = CoverPlayer(player, this, work)
        session = MediaLibrarySession.Builder(this, shown, Callback(core, player, shown, AutoLibrary(core), car, work))
            .setSessionActivity(open)
            .setBitmapLoader(ArtBitmapLoader(this))
            .setMediaButtonPreferences(car.buttons(full = false))
            // No place in the song sent every 3 seconds: Android Auto took
            // each as a new state and scrolled its queue back to the song
            // playing. The state carries its speed and when it was taken,
            // so controllers run the place on themselves; seeks, skips and
            // pauses still go out as they happen.
            .setPeriodicPositionUpdateEnabled(false)
            // Skip keeps its place on every controller: a Galaxy Watch
            // otherwise puts the like and shuffle buttons where skip goes.
            .setSessionExtras(
                Bundle().apply {
                    putBoolean(MediaConstants.EXTRAS_KEY_SLOT_RESERVATION_SEEK_TO_PREV, true)
                    putBoolean(MediaConstants.EXTRAS_KEY_SLOT_RESERVATION_SEEK_TO_NEXT, true)
                },
            )
            .build()
            .also { car.start(it) }
        // The car's Party pages follow the Party.
        val partyChanged = {
            Handler(Looper.getMainLooper()).post {
                session?.run {
                    notifyChildrenChanged(AutoLibrary.HOME, Int.MAX_VALUE, null)
                    notifyChildrenChanged(AutoLibrary.PARTY_MEMBERS, Int.MAX_VALUE, null)
                }
            }
            Unit
        }
        CarParty.watch(partyChanged)
        party = partyChanged
        // The Now playing widget follows the player, and moves on again as
        // the screen comes on (it rests while the screen is off).
        player.addListener(object : androidx.media3.common.Player.Listener {
            override fun onEvents(p: androidx.media3.common.Player, events: androidx.media3.common.Player.Events) {
                WidgetUpdater.player(this@PlaybackService, p)
            }
        })
        WidgetUpdater.player(this, player)
        screenOn = object : android.content.BroadcastReceiver() {
            override fun onReceive(context: android.content.Context, intent: Intent) {
                WidgetUpdater.screenOn(this@PlaybackService)
            }
        }.also { registerReceiver(it, android.content.IntentFilter(Intent.ACTION_SCREEN_ON)) }
        // A car, earbuds or headphones coming or going: the core's output
        // stays on the device it opened, which on Android may have left
        // (Android Auto's stream goes silent rather than following), so it
        // opens the default output again. Once at once, and once more after
        // Bluetooth has had time to take the route.
        val audio = getSystemService(AUDIO_SERVICE) as AudioManager
        val main = Handler(Looper.getMainLooper())
        val reopen = Runnable {
            core.audioDevicesChanged()
            SoundSync.follow(this)
        }
        SoundSync.follow(this)
        // How much later the output is heard than the speaker, for a Party
        // guest; measured again once a new route has settled.
        val latency = Runnable { OutputLatency.measure(this, core) }
        main.postDelayed(latency, 1000)
        devices = object : AudioDeviceCallback() {
            // Registering reports every device there already; only later
            // calls are changes.
            private var first = true
            override fun onAudioDevicesAdded(added: Array<out AudioDeviceInfo>) {
                if (first) { first = false; return }
                changed(added)
            }
            override fun onAudioDevicesRemoved(removed: Array<out AudioDeviceInfo>) = changed(removed)
            private fun changed(which: Array<out AudioDeviceInfo>) {
                if (which.none { it.isSink }) return
                main.removeCallbacks(reopen)
                reopen.run()
                main.postDelayed(reopen, 1500)
                main.removeCallbacks(latency)
                main.postDelayed(latency, 2500)
            }
        }.also { audio.registerAudioDeviceCallback(it, main) }
        // Tonearm's own icon in the status bar, not the generic one.
        setMediaNotificationProvider(
            DefaultMediaNotificationProvider.Builder(this).build().apply {
                setSmallIcon(R.drawable.ic_notification)
            },
        )
    }

    /**
     * The session's answers: to the phone's own screen, and to Android Auto,
     * which browses `library` and plays what is picked there.
     */
    private class Callback(
        private val core: Tonearm,
        private val player: TonearmPlayer,
        private val shown: CoverPlayer,
        private val library: AutoLibrary,
        private val car: CarControls,
        /** The car's browsing reaches the network, so it runs off the main thread. */
        private val work: ListeningExecutorService,
    ) : MediaLibrarySession.Callback {
        /** Android Auto's controllers now: the session gives a car the cover's link. */
        private val cars = mutableSetOf<MediaSession.ControllerInfo>()

        override fun onDisconnected(session: MediaSession, controller: MediaSession.ControllerInfo) {
            CarLag.disconnected(controller.uid)
            if (cars.remove(controller)) shown.carConnected = cars.isNotEmpty()
        }

        /** Everyone gets the usual commands, plus shuffle, repeat and like. */
        override fun onConnect(session: MediaSession, controller: MediaSession.ControllerInfo): MediaSession.ConnectionResult {
            val commands = MediaSession.ConnectionResult.DEFAULT_SESSION_AND_LIBRARY_COMMANDS.buildUpon()
                // No search in the car yet: without it, Android Auto shows no search button.
                .remove(SessionCommand.COMMAND_CODE_LIBRARY_SEARCH)
                .apply { car.commands.forEach { add(it) } }
                .build()
            CarLag.connected(controller.uid, controller.packageName)
            if (session.isAutoCompanionController(controller) || session.isAutomotiveController(controller)) {
                cars += controller
                shown.carConnected = true
            }
            return MediaSession.ConnectionResult.AcceptedResultBuilder(session, controller)
                .setAvailableSessionCommands(commands)
                // Play, pause and skip for every controller. Media3 gives
                // ones it doesn't trust (a Galaxy Watch's plugin) only the
                // read-only commands, so the watch showed the song but its
                // buttons were greyed out or did nothing.
                .setAvailablePlayerCommands(MediaSession.ConnectionResult.DEFAULT_PLAYER_COMMANDS)
                .setMediaButtonPreferences(car.buttons(car.wantsFull(session, controller)))
                .build()
        }

        /** Which app asked for a skip, in logcat: the earbuds, the
         *  notification, a watch, the car or this app. */
        override fun onPlayerInteractionFinished(
            session: MediaSession,
            controller: MediaSession.ControllerInfo,
            playerCommands: androidx.media3.common.Player.Commands,
        ) {
            val skips = listOf(
                androidx.media3.common.Player.COMMAND_SEEK_TO_NEXT,
                androidx.media3.common.Player.COMMAND_SEEK_TO_NEXT_MEDIA_ITEM,
                androidx.media3.common.Player.COMMAND_SEEK_TO_MEDIA_ITEM,
            )
            if (skips.any { playerCommands.contains(it) }) {
                android.util.Log.i("Tonearm", "song change: skip asked by ${controller.packageName}")
            }
        }

        override fun onCustomCommand(
            session: MediaSession,
            controller: MediaSession.ControllerInfo,
            customCommand: SessionCommand,
            args: Bundle,
        ): ListenableFuture<SessionResult> {
            car.press(customCommand.customAction)
            return Futures.immediateFuture(SessionResult(SessionResult.RESULT_SUCCESS))
        }

        override fun onGetLibraryRoot(
            session: MediaLibrarySession,
            browser: MediaSession.ControllerInfo,
            params: LibraryParams?,
        ): ListenableFuture<LibraryResult<MediaItem>> {
            // Folders of albums show as a grid, songs as a list, unless a
            // folder says otherwise.
            val style = Bundle().apply {
                putBoolean(AutoLibrary.STYLE_SUPPORTED, true)
                putInt(MediaConstants.EXTRAS_KEY_CONTENT_STYLE_BROWSABLE, AutoLibrary.GRID)
                putInt(MediaConstants.EXTRAS_KEY_CONTENT_STYLE_PLAYABLE, AutoLibrary.LIST)
            }
            // Asked for what played last (Android Auto starting up): the
            // queue as it was left, if there is one.
            if (params?.isRecent == true) {
                if (core.queue().isEmpty()) return Futures.immediateFuture(LibraryResult.ofError(SessionError.ERROR_NOT_SUPPORTED))
                return Futures.immediateFuture(
                    LibraryResult.ofItem(library.recentRoot(), LibraryParams.Builder().setRecent(true).setExtras(style).build()),
                )
            }
            return Futures.immediateFuture(
                LibraryResult.ofItem(library.root(), LibraryParams.Builder().setExtras(style).build()),
            )
        }

        /** Any page the car opens can be followed, so a change to it (a
         *  Party starting or ending on Home) reaches the car. Media3's own
         *  check looks the page up through onGetItem, which this library
         *  doesn't answer, and so turned every subscription away. */
        override fun onSubscribe(
            session: MediaLibrarySession,
            browser: MediaSession.ControllerInfo,
            parentId: String,
            params: LibraryParams?,
        ): ListenableFuture<LibraryResult<Void>> = Futures.immediateFuture(LibraryResult.ofVoid())

        override fun onGetChildren(
            session: MediaLibrarySession,
            browser: MediaSession.ControllerInfo,
            parentId: String,
            page: Int,
            pageSize: Int,
            params: LibraryParams?,
        ): ListenableFuture<LibraryResult<ImmutableList<MediaItem>>> = work.submit<LibraryResult<ImmutableList<MediaItem>>> {
            try {
                val all = library.children(parentId)
                val from = (page.toLong() * pageSize).coerceAtMost(all.size.toLong()).toInt()
                val to = (from.toLong() + pageSize).coerceAtMost(all.size.toLong()).toInt()
                LibraryResult.ofItemList(ImmutableList.copyOf(all.subList(from, to)), params)
            } catch (e: Exception) {
                LibraryResult.ofError(SessionError.ERROR_IO)
            }
        }

        /**
         * Picked in the car: the queue the phone would play for the same tap,
         * handed to the player whole, so its songs keep their details. Anything
         * else (the phone's own screen, a resumed queue) passes as it is.
         */
        override fun onSetMediaItems(
            mediaSession: MediaSession,
            controller: MediaSession.ControllerInfo,
            mediaItems: MutableList<MediaItem>,
            startIndex: Int,
            startPositionMs: Long,
        ): ListenableFuture<MediaSession.MediaItemsWithStartPosition> {
            voiceAsked(mediaItems)?.let { asked ->
                return work.submit<MediaSession.MediaItemsWithStartPosition> {
                    val pick = try {
                        core.voicePick(asked)
                    } catch (e: Exception) {
                        android.util.Log.w("Tonearm", "voice: nothing to play: ${e.message}")
                        throw e
                    }
                    if (pick.songs.isEmpty()) return@submit asItIs() ?: throw IllegalStateException("Nothing to play")
                    core.playingFromNext(pick.from)
                    player.pending = pick.songs
                    MediaSession.MediaItemsWithStartPosition(pick.songs.map(TonearmPlayer::mediaItem), 0, C.TIME_UNSET)
                }
            }
            val picked = mediaItems.singleOrNull()?.mediaId
            // A Party action (End Party, Remove): done, and the car is handed
            // back the queue as it is, so the music carries on untouched.
            if (picked != null && library.isAction(picked)) {
                library.act(picked)
                val queue = asItIs() ?: return Futures.immediateFailedFuture(UnsupportedOperationException("done"))
                return Futures.immediateFuture(queue)
            }
            if (picked == null || !library.knows(picked)) {
                return super.onSetMediaItems(mediaSession, controller, mediaItems, startIndex, startPositionMs)
            }
            return work.submit<MediaSession.MediaItemsWithStartPosition> {
                if (library.resumes(picked)) return@submit asItIs() ?: throw IllegalStateException("Nothing to play")
                val (songs, start) = library.queueFor(picked) ?: throw IllegalStateException("gone")
                if (songs.isEmpty()) throw IllegalStateException("Nothing to play")
                player.pending = songs
                MediaSession.MediaItemsWithStartPosition(songs.map(TonearmPlayer::mediaItem), start, C.TIME_UNSET)
            }
        }

        /** The queue as it is, from where it is, which the player then leaves
         *  untouched. Null with no queue. */
        private fun asItIs(): MediaSession.MediaItemsWithStartPosition? {
            val queue = core.queue().ifEmpty { return null }
            val p = core.playback()
            player.keepQueue = true
            return MediaSession.MediaItemsWithStartPosition(
                queue.map(TonearmPlayer::mediaItem), p.index.toInt().coerceIn(0, queue.size - 1), p.positionMs.toLong(),
            )
        }

        /** Songs come by their video id, with no link: the core finds the
         *  stream itself. Media3 otherwise turns away items without one. */
        override fun onAddMediaItems(
            mediaSession: MediaSession,
            controller: MediaSession.ControllerInfo,
            mediaItems: MutableList<MediaItem>,
        ): ListenableFuture<MutableList<MediaItem>> = Futures.immediateFuture(mediaItems)

        /** Play pressed on headphones or the lock screen with nothing
         *  loaded: carry on the queue the core has. */
        override fun onPlaybackResumption(
            mediaSession: MediaSession,
            controller: MediaSession.ControllerInfo,
            isForPlayback: Boolean,
        ): ListenableFuture<MediaSession.MediaItemsWithStartPosition> {
            val queue = core.queue()
            if (queue.isEmpty()) {
                return Futures.immediateFailedFuture(UnsupportedOperationException("nothing to resume"))
            }
            val index = core.playback().index.toInt().coerceIn(0, queue.size - 1)
            return Futures.immediateFuture(
                MediaSession.MediaItemsWithStartPosition(
                    queue.map(TonearmPlayer::mediaItem), index, C.TIME_UNSET,
                ),
            )
        }
    }

    override fun onGetSession(controllerInfo: MediaSession.ControllerInfo): MediaLibrarySession? = session

    private val main = Handler(Looper.getMainLooper())

    /** A widget's button or a headset's key starts this in the foreground,
     *  and Android ends the app when no notification follows. Media3 has one
     *  only once something plays, so until then this one stands in, and it
     *  goes again when nothing does: an empty queue, say. */
    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        if (intent?.action == Intent.ACTION_MEDIA_BUTTON && !isPlaybackOngoing) {
            standIn()
            main.removeCallbacks(standDown)
            main.postDelayed(standDown, if ((session?.player?.mediaItemCount ?: 0) == 0) 1_000 else 10_000)
        }
        return super.onStartCommand(intent, flags, startId)
    }

    private fun standIn() {
        val channel = DefaultMediaNotificationProvider.DEFAULT_CHANNEL_ID
        val manager = getSystemService(NotificationManager::class.java)
        if (manager.getNotificationChannel(channel) == null) {
            manager.createNotificationChannel(NotificationChannel(channel, "Now playing", NotificationManager.IMPORTANCE_LOW))
        }
        val shown = NotificationCompat.Builder(this, channel).setSmallIcon(R.drawable.ic_notification).setContentTitle("Tonearm").build()
        val kind = if (Build.VERSION.SDK_INT >= 29) ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PLAYBACK else 0
        runCatching { ServiceCompat.startForeground(this, DefaultMediaNotificationProvider.DEFAULT_NOTIFICATION_ID, shown, kind) }
    }

    private val standDown = Runnable {
        if (isPlaybackOngoing) return@Runnable
        ServiceCompat.stopForeground(this, ServiceCompat.STOP_FOREGROUND_REMOVE)
        if ((session?.player?.mediaItemCount ?: 0) == 0) stopSelf() else triggerNotificationUpdate()
    }

    /** Swiped away from recents: the music stops only if it wasn't playing. */
    override fun onTaskRemoved(rootIntent: Intent?) {
        Reopen.taskRemoved()
        val player = session?.player
        if (player == null || !player.playWhenReady || player.mediaItemCount == 0) {
            stopSelf()
        }
    }

    override fun onDestroy() {
        main.removeCallbacks(standDown)
        // Discord would keep showing the last song otherwise.
        runCatching { tonearmCore.endPresence() }
        screenOn?.let { runCatching { unregisterReceiver(it) } }
        screenOn = null
        WidgetUpdater.stopped(this)
        ConnectRouting.unwatch(this, routes)
        routes = null
        devices?.let { (getSystemService(AUDIO_SERVICE) as AudioManager).unregisterAudioDeviceCallback(it) }
        devices = null
        controls?.stop()
        controls = null
        party?.let(CarParty::unwatch)
        party = null
        session?.run {
            player.release()
            release()
        }
        session = null
        super.onDestroy()
    }
}
