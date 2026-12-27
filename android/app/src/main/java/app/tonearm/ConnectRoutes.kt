package app.tonearm

import android.content.ComponentName
import android.media.MediaRoute2Info
import android.media.MediaRoute2ProviderService
import android.media.MediaRouter2
import android.media.RouteDiscoveryPreference
import android.media.RouteListingPreference
import android.media.RoutingSessionInfo
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import androidx.annotation.RequiresApi
import java.util.concurrent.Executors
import uniffi.tonearm_android.CastKind
import uniffi.tonearm_android.CastState

/**
 * Tonearm Connect's devices and the Cast devices on the network as Android's
 * media routes, the way Spotify Connect does it: the phone's media controls
 * (Samsung's panel, Android's output switcher, the lock screen) then name the
 * device that plays ("ELI-DESKTOP") instead of "Other device", and the output
 * switcher can move playback to any of them.
 *
 * While this phone is a remote or casts, the device playing has a routing session
 * here, [ConnectRouting.SESSION]; the player's device info points at it (see
 * TonearmPlayer), which is how Android ties the two together. Routes carry
 * only Tonearm's own [ConnectRouting.FEATURE], so other apps never see them.
 */
@RequiresApi(Build.VERSION_CODES.R)
class ConnectRoutes : MediaRoute2ProviderService() {
    private val main = Handler(Looper.getMainLooper())
    private val work = Executors.newSingleThreadExecutor()
    private val core get() = tonearmCore

    /** What picking a route does. */
    private sealed interface Target {
        /** It plays there already. */
        data object Playing : Target
        /** A Tonearm Connect device, by its place in connect_view's list. */
        data class Connect(val index: Int) : Target
        /** A Cast device, by its id: its place changes as devices are found. */
        data class Cast(val id: String) : Target
    }

    /** The devices as last published, by route id. */
    private var routes: Map<String, Target> = emptyMap()
    private var published: List<MediaRoute2Info>? = null
    private var session: RoutingSessionInfo? = null
    private var seen = ULong.MAX_VALUE
    private var castSeen: CastState? = null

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

    /** Publishes the devices and the session again when Connect or the cast changed. */
    private fun refresh(force: Boolean = false) {
        val version = runCatching { core.connectVersion() }.getOrNull() ?: return
        val cast = runCatching { core.castState() }.getOrNull() ?: return
        val view = runCatching { core.connectView() }.getOrNull() ?: return
        // As the Devices sheet: a remote's device plays, whatever is cast to.
        val castTo = cast.devices.getOrNull(cast.active).takeIf { view.remote.isEmpty() }
        val volume = if (castTo != null) cast.volume else runCatching { core.connectRemoteVolume() }.getOrNull()
        val step = volume?.let { Math.round(it * VOLUME_STEPS) } ?: -1
        if (!force && version == seen && step == lastStep && cast == castSeen) return
        seen = version
        castSeen = cast
        lastStep = step
        val found = HashMap<String, Target>()
        fun route(id: String, name: String, kind: String, line: String, playing: Boolean, cast: String? = null) =
            MediaRoute2Info.Builder(id, name)
                .addFeature(ConnectRouting.FEATURE)
                .setDescription(line.ifEmpty { "Tonearm Connect" })
                .setConnectionState(if (playing) MediaRoute2Info.CONNECTION_STATE_CONNECTED else MediaRoute2Info.CONNECTION_STATE_DISCONNECTED)
                .setVolumeHandling(if (playing && volume != null) MediaRoute2Info.PLAYBACK_VOLUME_VARIABLE else MediaRoute2Info.PLAYBACK_VOLUME_FIXED)
                .setVolumeMax(VOLUME_STEPS)
                .setVolume(if (playing && step >= 0) step else 0)
                .also { if (Build.VERSION.SDK_INT >= 34) it.setType(typeOf(kind)) }
                // Google lists the same speakers: the shared id makes one row of the two.
                .also { if (Build.VERSION.SDK_INT >= 34 && cast != null) it.setDeduplicationIds(setOf(cast)) }
                .build()
        // The device playing isn't in connect_view's list (the Devices sheet
        // shows it on its own, at the top): its route comes first, and
        // picking it moves nothing.
        val list = buildList {
            if (view.remote.isNotEmpty()) {
                val id = routeId(view.remote)
                found[id] = Target.Playing
                add(route(id, view.remote, view.remoteKind, "Tonearm Connect", playing = true))
            }
            view.devices.forEachIndexed { i, device ->
                if (device.here) return@forEachIndexed
                val id = routeId(device.name)
                if (id in found) return@forEachIndexed
                found[id] = Target.Connect(i)
                add(route(id, device.name, device.kind, device.line, playing = false))
            }
            for (device in cast.devices) {
                val id = castId(device.id)
                if (id in found) continue
                val playing = device == castTo
                found[id] = if (playing) Target.Playing else Target.Cast(device.id)
                val line = if (device.kind == CastKind.GROUP) "Speaker group" else device.model
                add(route(id, device.name, device.kind.name, line, playing, device.id))
            }
        }
        routes = found
        if (list != published) {
            published = list
            notifyRoutes(list)
            if (Build.VERSION.SDK_INT >= 34) prefer(list)
        }
        // The session: open while this phone controls another device or casts.
        val playingName = castTo?.name ?: view.remote
        val playingId = (castTo?.let { castId(it.id) } ?: routeId(view.remote)).takeIf { it in found }
        if (playingId == null) {
            if (session != null) {
                session = null
                notifySessionReleased(ConnectRouting.SESSION)
            }
            return
        }
        val info = RoutingSessionInfo.Builder(ConnectRouting.SESSION, packageName)
            .setName(playingName)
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

    /** Puts Tonearm's routes first in the output switcher, so of two for one
     *  speaker the row kept is the one Tonearm can play to, not Google's. */
    @RequiresApi(34)
    private fun prefer(list: List<MediaRoute2Info>) {
        val provider = ComponentName(this, ConnectRoutes::class.java).flattenToShortString()
        val items = list.map { RouteListingPreference.Item.Builder("$provider:${it.id}").build() }
        runCatching {
            MediaRouter2.getInstance(this).setRouteListingPreference(
                RouteListingPreference.Builder().setItems(items).setUseSystemOrdering(false).build(),
            )
        }
    }

    /** Moves playback to the route's device, off the main thread, then shows it. */
    private fun pick(routeId: String, then: () -> Unit = {}) {
        val target = routes[routeId] ?: return then()
        if (target == Target.Playing) return then()
        work.execute {
            runCatching {
                when (target) {
                    is Target.Connect -> core.connectPick(target.index.toUInt())
                    is Target.Cast -> {
                        // What plays on another of the account's devices comes
                        // to this phone first, which then casts it.
                        connectHere()
                        val at = core.castState().devices.indexOfFirst { it.id == target.id }
                        if (at >= 0) core.castPick(at, phoneName(this))
                    }
                    Target.Playing -> {}
                }
            }
            main.postDelayed({ refresh(force = true); then() }, 600)
        }
    }

    /** Back to this phone, from the Cast device or the account's device playing. */
    private fun pickHere() {
        work.execute {
            runCatching {
                if (core.casting()) core.castPick(-1, phoneName(this))
                connectHere()
            }
            main.postDelayed({ refresh(force = true) }, 600)
        }
    }

    /** While a remote, moves playback to this phone: its own line in the list. */
    private fun connectHere() {
        val view = core.connectView()
        val here = view.devices.indexOfFirst { it.here }
        if (view.remote.isNotEmpty() && here >= 0) core.connectPick(here.toUInt())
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
            notifySessionReleased(ConnectRouting.SESSION)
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
        work.execute { runCatching { if (core.casting()) core.castVolume(level) else core.connectVolume(level) } }
    }

    override fun onDiscoveryPreferenceChanged(preference: RouteDiscoveryPreference) {
        refresh(force = true)
    }

    companion object {
        /** Volume in the same steps as the player's (TonearmPlayer). */
        private const val VOLUME_STEPS = 20

        private fun routeId(name: String) = "connect:$name"

        private fun castId(id: String) = "cast:$id"

        @RequiresApi(34)
        private fun typeOf(kind: String) = when (kind) {
            "computer" -> MediaRoute2Info.TYPE_REMOTE_COMPUTER
            "tablet" -> MediaRoute2Info.TYPE_REMOTE_TABLET
            "phone" -> MediaRoute2Info.TYPE_REMOTE_SMARTPHONE
            CastKind.SPEAKER.name -> MediaRoute2Info.TYPE_REMOTE_SPEAKER
            CastKind.SCREEN.name -> MediaRoute2Info.TYPE_REMOTE_TV
            CastKind.GROUP.name -> MediaRoute2Info.TYPE_GROUP
            else -> MediaRoute2Info.TYPE_UNKNOWN
        }
    }
}

/**
 * What the rest of the app needs of [ConnectRoutes]. Apart from it, because
 * before Android 11 so much as naming that class crashes: what it is built on
 * is missing there.
 */
object ConnectRouting {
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
        ComponentName(context, "app.tonearm.ConnectRoutes").flattenToShortString() + ":" + SESSION
}
