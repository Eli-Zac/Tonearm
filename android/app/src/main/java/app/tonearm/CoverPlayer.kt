package app.tonearm

import android.content.Context
import android.os.Handler
import android.os.Looper
import androidx.media3.common.C
import androidx.media3.common.DeviceInfo
import androidx.media3.common.FlagSet
import androidx.media3.common.ForwardingPlayer
import androidx.media3.common.MediaMetadata
import androidx.media3.common.Player
import androidx.media3.common.util.UnstableApi
import java.util.concurrent.ExecutorService

/**
 * The player as the media session shows it: the song's cover goes out as
 * the picture itself, not as a link to it. A Galaxy Watch's media bridge
 * takes the link when there is one, can't open it, and shows no cover;
 * given only the picture, it shows it. Android Auto is the other way
 * round (it wants the link), so while a car is connected the link stays.
 *
 * The app's own screens read the song's item, not this, so they keep the
 * link. A cover not on disk yet is fetched, and the session told once it is.
 */
@UnstableApi
class CoverPlayer(player: Player, private val context: Context, private val work: ExecutorService) :
    ForwardingPlayer(player) {
    private val main = Handler(Looper.getMainLooper())
    private val listeners = mutableListOf<Player.Listener>()

    /** The last cover read, so the session's frequent asks don't reread it. */
    private var bytes: Pair<String, ByteArray>? = null
    /** The cover being fetched, so it is fetched once. */
    private var fetching: String? = null

    /** A car is connected: the session carries the link as before. */
    var carConnected = false
        set(value) {
            if (field == value) return
            field = value
            changed()
        }

    init {
        // The player's own change carries its details, link and all, and
        // the session's controllers (a watch's bridge among them) take
        // those as they are. Straight after, they get this version.
        player.addListener(object : Player.Listener {
            override fun onMediaMetadataChanged(mediaMetadata: MediaMetadata) {
                main.post { changed() }
            }

            // Playing on another device or here again: the car's artist
            // line names the device, or stops naming it.
            override fun onDeviceInfoChanged(deviceInfo: DeviceInfo) {
                main.post { changed() }
            }
        })
    }

    /** Each listener as handed on: told this player's device info, not the
     *  wrapped player's, as the session takes it from the event. */
    private val handedOn = HashMap<Player.Listener, Player.Listener>()

    override fun addListener(listener: Player.Listener) {
        listeners += listener
        val wrapper = object : Player.Listener by listener {
            override fun onDeviceInfoChanged(deviceInfo: DeviceInfo) = listener.onDeviceInfoChanged(getDeviceInfo())
        }
        handedOn[listener] = wrapper
        super.addListener(wrapper)
    }

    override fun removeListener(listener: Player.Listener) {
        listeners -= listener
        super.removeListener(handedOn.remove(listener) ?: listener)
    }

    /** The device the music plays on while this phone is its remote: the
     *  Tonearm Connect device, or the Cast device. Null while it plays here. */
    private fun elsewhere(): String? {
        val core = (context.applicationContext as TonearmApp).core
        val playback = core.playback()
        if (playback.connect && playback.party.startsWith("Playing on ")) return playback.party.removePrefix("Playing on ")
        if (core.casting()) {
            val cast = core.castState()
            return cast.devices.getOrNull(cast.active)?.name
        }
        return null
    }

    /** In the car, playback elsewhere shows as the device's name before the
     *  artist ("On Eli's laptop • Wisp"): reported as remote, Android Auto
     *  says only "On another device". The car's volume is its own anyway. */
    override fun getDeviceInfo(): DeviceInfo {
        val info = super.getDeviceInfo()
        if (carConnected && info.playbackType == DeviceInfo.PLAYBACK_TYPE_REMOTE && elsewhere() != null) return DeviceInfo.UNKNOWN
        return info
    }

    override fun getMediaMetadata(): MediaMetadata {
        val meta = super.getMediaMetadata()
        if (carConnected) {
            val device = elsewhere() ?: return meta
            val artist = meta.artist?.toString().orEmpty()
            return meta.buildUpon().setArtist(if (artist.isEmpty()) "On $device" else "On $device • $artist").build()
        }
        val source = ArtProvider.source(meta.artworkUri) ?: return meta
        val data = bytes?.takeIf { it.first == source }?.second
            ?: ArtProvider.cached(context, source)?.let { file -> runCatching { file.readBytes() }.getOrNull() }
                ?.also { bytes = source to it }
        if (data == null) fetch(source)
        prefetchNext()
        return meta.buildUpon()
            .setArtworkUri(null)
            .setArtworkData(data, data?.let { MediaMetadata.PICTURE_TYPE_FRONT_COVER })
            .build()
    }

    /**
     * The next two songs' covers, fetched ahead: a cover on disk when its
     * song starts goes out with the song's first details. One added later
     * reaches the watch most times, not every time.
     */
    private fun prefetchNext() {
        var index = currentMediaItemIndex
        repeat(2) {
            index = currentTimeline.getNextWindowIndex(index, repeatMode, shuffleModeEnabled)
            if (index == C.INDEX_UNSET) return
            val source = ArtProvider.source(getMediaItemAt(index).mediaMetadata.artworkUri) ?: return@repeat
            if (!prefetched.add(source)) return@repeat
            if (prefetched.size > 50) prefetched.remove(prefetched.first())
            if (ArtProvider.cached(context, source) == null) {
                work.execute { runCatching { ArtProvider.file(context, source) } }
            }
        }
    }
    private val prefetched = LinkedHashSet<String>()

    private fun fetch(source: String) {
        if (fetching == source) return
        fetching = source
        work.execute {
            val ok = runCatching { ArtProvider.file(context, source) }.isSuccess
            main.post {
                if (fetching == source) fetching = null
                // Still the song's cover: the session asks again and gets it.
                if (ok && ArtProvider.source(wrappedPlayer.mediaMetadata.artworkUri) == source) changed()
            }
        }
    }

    /** Tells the session the song's details (and where it plays) changed,
     *  so it reads them again. */
    private fun changed() {
        val meta = mediaMetadata
        val device = deviceInfo
        val events = Player.Events(
            FlagSet.Builder().add(Player.EVENT_MEDIA_METADATA_CHANGED).add(Player.EVENT_DEVICE_INFO_CHANGED).build(),
        )
        listeners.toList().forEach {
            it.onMediaMetadataChanged(meta)
            it.onDeviceInfoChanged(device)
            it.onEvents(this, events)
        }
    }
}
