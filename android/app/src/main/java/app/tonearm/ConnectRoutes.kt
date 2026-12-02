package app.tonearm

import android.media.MediaRoute2Info
import android.media.MediaRoute2ProviderService
import android.media.RouteDiscoveryPreference
import android.media.RoutingSessionInfo
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import androidx.annotation.RequiresApi
import java.util.concurrent.Executors

/**
 * Tonearm Connect's devices as Android's media routes, the way Spotify
 * Connect does it: the phone's media controls (Samsung's panel, Android's
 * output switcher, the lock screen) then name the device that plays
 * ("ELI-DESKTOP") instead of "Other device", and the output switcher can
 * move playback to any of them.
 *
 * While this phone is a remote, the device playing has a routing session
 * here, [SESSION]; the player's device info points at it (see
 * TonearmPlayer), which is how Android ties the two together. Routes carry
 * only Tonearm's own [FEATURE], so other apps never see them.
 */
@RequiresApi(Build.VERSION_CODES.R)
class ConnectRoutes : MediaRoute2ProviderService() {
    private val main = Handler(Looper.getMainLooper())
    private val work = Executors.newSingleThreadExecutor()
    private val core get() = (applicationContext as TonearmApp).core

    /** The devices as last published: route id to its place in connect_view's list. */
    private var routes: Map<String, Int> = emptyMap()
    private var published: List<MediaRoute2Info>? = null
    private var session: RoutingSessionInfo? = null
    private var seen = ULong.MAX_VALUE

    private val poll = object : Runnable {
        override fun run() {
            refresh()
            main.postDelayed(this, 1000)
        }
    }

    override fun onCreate() {
        super.onCreate()
        main.post(poll)
    }

    override fun onDestroy() {
        main.removeCallbacks(poll)
        work.shutdown()
        super.onDestroy()
    }

    /** Publishes the devices and the session again when Connect changed. */
    private fun refresh(force: Boolean = false) {
        val version = runCatching { core.connectVersion() }.getOrNull() ?: return
        val volume = runCatching { core.connectRemoteVolume() }.getOrNull()
        val step = volume?.let { Math.round(it * VOLUME_STEPS) } ?: -1
        if (!force && version == seen && step == lastStep) return
        seen = version
        lastStep = step
        val view = runCatching { core.connectView() }.getOrNull() ?: return
        val found = HashMap<String, Int>()
        fun route(id: String, name: String, kind: String, line: String, playing: Boolean) =
            MediaRoute2Info.Builder(id, name)
                .addFeature(FEATURE)
                .setDescription(line.ifEmpty { "Tonearm Connect" })
                .setConnectionState(if (playing) MediaRoute2Info.CONNECTION_STATE_CONNECTED else MediaRoute2Info.CONNECTION_STATE_DISCONNECTED)
                .setVolumeHandling(if (playing && volume != null) MediaRoute2Info.PLAYBACK_VOLUME_VARIABLE else MediaRoute2Info.PLAYBACK_VOLUME_FIXED)
                .setVolumeMax(VOLUME_STEPS)
                .setVolume(if (playing && step >= 0) step else 0)
                .also { if (Build.VERSION.SDK_INT >= 34) it.setType(typeOf(kind)) }
                .build()
        // The device playing isn't in connect_view's list (the Devices sheet
        // shows it on its own, at the top): its route comes first, and
        // picking it moves nothing (-1).
        val list = buildList {
            if (view.remote.isNotEmpty()) {
                val id = routeId(view.remote)
                found[id] = -1
                add(route(id, view.remote, view.remoteKind, "Tonearm Connect", playing = true))
            }
            view.devices.forEachIndexed { i, device ->
                if (device.here) return@forEachIndexed
                val id = routeId(device.name)
                if (id in found) return@forEachIndexed
                found[id] = i
                add(route(id, device.name, device.kind, device.line, playing = false))
            }
        }
        routes = found
        if (list != published) {
            published = list
            notifyRoutes(list)
        }
        // The session: open while this phone controls another device.
        val playingId = view.remote.takeIf { it.isNotEmpty() }?.let(::routeId)?.takeIf { it in found }
        if (playingId == null) {
            if (session != null) {
                session = null
                notifySessionReleased(SESSION)
            }
            return
        }
        val info = RoutingSessionInfo.Builder(SESSION, packageName)
            .setName(view.remote)
            .addSelectedRoute(playingId)
            .apply { found.keys.filter { it != playingId }.forEach { addTransferableRoute(it) } }
            .setVolumeHandling(if (volume != null) MediaRoute2Info.PLAYBACK_VOLUME_VARIABLE else MediaRoute2Info.PLAYBACK_VOLUME_FIXED)
            .setVolumeMax(VOLUME_STEPS)
            .setVolume(step.coerceAtLeast(0))
            .build()
        val opened = session
        session = info
        when {
            opened == null -> notifySessionCreated(REQUEST_ID_NONE, info)
            opened != info -> notifySessionUpdated(info)
        }
    }
    private var lastStep = -2

    /** Moves playback to the route's device, off the main thread, then shows it. */
    private fun pick(routeId: String, then: () -> Unit = {}) {
        val index = routes[routeId] ?: return then()
        // The device playing already.
        if (index < 0) return then()
        work.execute {
            runCatching { core.connectPick(index.toUInt()) }
            main.postDelayed({ refresh(force = true); then() }, 600)
        }
    }

    /** Back to this phone: its own line in the list. */
    private fun pickHere() {
        work.execute {
            val view = runCatching { core.connectView() }.getOrNull() ?: return@execute
            val here = view.devices.indexOfFirst { it.here }
            if (here >= 0) runCatching { core.connectPick(here.toUInt()) }
            main.postDelayed({ refresh(force = true) }, 600)
        }
    }

    override fun onCreateSession(requestId: Long, packageName: String, routeId: String, sessionHints: Bundle?) {
        if (routeId !in routes) {
            notifyRequestFailed(requestId, REASON_ROUTE_NOT_AVAILABLE)
            return
        }
        pick(routeId) {
            val info = session
            if (info != null) {
                notifySessionCreated(requestId, info)
            } else {
                notifyRequestFailed(requestId, REASON_UNKNOWN_ERROR)
            }
        }
    }

    override fun onReleaseSession(requestId: Long, sessionId: String) {
        // Released from the output switcher (this phone picked): it plays here.
        if (session != null) {
            session = null
            notifySessionReleased(SESSION)
            pickHere()
        }
    }

    override fun onTransferToRoute(requestId: Long, sessionId: String, routeId: String) = pick(routeId)

    override fun onSelectRoute(requestId: Long, sessionId: String, routeId: String) = pick(routeId)

    override fun onDeselectRoute(requestId: Long, sessionId: String, routeId: String) {}

    override fun onSetRouteVolume(requestId: Long, routeId: String, volume: Int) = setVolume(volume)

    override fun onSetSessionVolume(requestId: Long, sessionId: String, volume: Int) = setVolume(volume)

    private fun setVolume(volume: Int) {
        val level = volume.coerceIn(0, VOLUME_STEPS) / VOLUME_STEPS.toFloat()
        work.execute { runCatching { core.connectVolume(level) } }
    }

    override fun onDiscoveryPreferenceChanged(preference: RouteDiscoveryPreference) {
        refresh(force = true)
    }

    companion object {
        /**
         * Asks Android for Tonearm's own routes while the player lives: the
         * provider is only scanned for Tonearm itself, and only while Tonearm
         * asks. Returns what [unwatch] takes; null before Android 11.
         */
        fun watch(context: android.content.Context): Any? {
            if (Build.VERSION.SDK_INT < Build.VERSION_CODES.R) return null
            val router = android.media.MediaRouter2.getInstance(context)
            val callback = object : android.media.MediaRouter2.RouteCallback() {}
            router.registerRouteCallback(
                context.mainExecutor,
                callback,
                RouteDiscoveryPreference.Builder(listOf(FEATURE), true).build(),
            )
            return callback
        }

        fun unwatch(context: android.content.Context, watching: Any?) {
            if (Build.VERSION.SDK_INT < Build.VERSION_CODES.R) return
            val callback = watching as? android.media.MediaRouter2.RouteCallback ?: return
            android.media.MediaRouter2.getInstance(context).unregisterRouteCallback(callback)
        }

        /** Tonearm's own route feature: only Tonearm asks for it. */
        const val FEATURE = "app.tonearm.CONNECT"

        /** The routing session of the device this phone controls. The
         *  player's device info names it as its routing controller. */
        const val SESSION = "connect"

        /** The session as Android knows it: the provider's id, then
         *  [SESSION]. Android matches the media session's routing
         *  controller to it by this; the bare id needs an owner package
         *  that Android leaves unset for a provider's own sessions. */
        fun sessionId(context: android.content.Context): String =
            android.content.ComponentName(context, ConnectRoutes::class.java).flattenToShortString() + ":" + SESSION

        /** Volume in the same steps as the player's (TonearmPlayer). */
        private const val VOLUME_STEPS = 20

        private fun routeId(name: String) = "connect:$name"

        @RequiresApi(34)
        private fun typeOf(kind: String) = when (kind) {
            "computer" -> MediaRoute2Info.TYPE_REMOTE_COMPUTER
            "tablet" -> MediaRoute2Info.TYPE_REMOTE_TABLET
            "phone" -> MediaRoute2Info.TYPE_REMOTE_SMARTPHONE
            else -> MediaRoute2Info.TYPE_UNKNOWN
        }
    }
}
