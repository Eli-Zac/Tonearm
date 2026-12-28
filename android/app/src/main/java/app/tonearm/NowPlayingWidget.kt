package app.tonearm

import android.app.PendingIntent
import android.appwidget.AppWidgetManager
import android.appwidget.AppWidgetProvider
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.os.PowerManager
import android.os.SystemClock
import android.view.KeyEvent
import android.view.View
import android.widget.RemoteViews
import androidx.media3.common.Player
import androidx.media3.common.util.UnstableApi
import java.util.concurrent.Executors

/**
 * The Now playing widget: the cover as its background, and over it, as the
 * widget's own settings say (WidgetSettingsActivity, from the launcher's
 * Customize), the song, the device it plays on, the progress bar and the
 * play buttons. It follows the playback service ([WidgetUpdater]).
 */
class NowPlayingWidget : AppWidgetProvider() {
    override fun onUpdate(context: Context, manager: AppWidgetManager, ids: IntArray) {
        WidgetUpdater.refresh(context)
    }

    override fun onAppWidgetOptionsChanged(context: Context, manager: AppWidgetManager, id: Int, options: Bundle) {
        WidgetUpdater.refresh(context)
    }

    override fun onDeleted(context: Context, ids: IntArray) {
        ids.forEach { WidgetParts.forget(context, it) }
    }
}

/** What a widget shows over its cover: its own setting, all on at first. */
data class WidgetParts(val song: Boolean, val device: Boolean, val progress: Boolean, val controls: Boolean) {
    companion object {
        private const val PREFS = "widgets"
        private val KEYS = listOf("song", "device", "progress", "controls")

        fun of(context: Context, id: Int): WidgetParts {
            val p = context.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
            return WidgetParts(
                p.getBoolean("$id.song", true),
                p.getBoolean("$id.device", true),
                p.getBoolean("$id.progress", true),
                p.getBoolean("$id.controls", true),
            )
        }

        fun save(context: Context, id: Int, parts: WidgetParts) {
            context.getSharedPreferences(PREFS, Context.MODE_PRIVATE).edit()
                .putBoolean("$id.song", parts.song)
                .putBoolean("$id.device", parts.device)
                .putBoolean("$id.progress", parts.progress)
                .putBoolean("$id.controls", parts.controls)
                .apply()
        }

        fun forget(context: Context, id: Int) {
            val edit = context.getSharedPreferences(PREFS, Context.MODE_PRIVATE).edit()
            (KEYS + "lyrics").forEach { edit.remove("$id.$it") }
            edit.apply()
        }
    }
}

/**
 * Keeps the widgets in step with what plays: the song, cover and device
 * when they change, and while it plays with the screen on, the progress bar
 * each second (a partial update, the cover not sent again).
 */
@UnstableApi
object WidgetUpdater {
    /** What plays, as last heard from the player. */
    private data class Now(
        val id: String?,
        val title: String,
        val artist: String,
        val cover: String?,
        /** The device it plays on: "This phone", or a Connect or Cast device. */
        val device: String,
        val playing: Boolean,
        val positionMs: Long,
        /** When `positionMs` was read (elapsedRealtime). */
        val at: Long,
        val durationMs: Long,
    ) {
        fun position(): Long =
            if (playing) positionMs + (SystemClock.elapsedRealtime() - at) else positionMs
    }

    private val main = Handler(Looper.getMainLooper())
    private val work = Executors.newSingleThreadExecutor()
    private var now: Now? = null
    /** The cover drawn, by its source. */
    private var art: Pair<String, Bitmap?>? = null
    private var artLoading: String? = null
    private var appContext: Context? = null
    private val tick = Runnable { tick() }

    /** The player changed: called by the playback service, on the main thread. */
    fun player(context: Context, player: Player) {
        val item = player.currentMediaItem
        if (item == null) {
            if (now != null) {
                now = null
                refresh(context)
            }
            return
        }
        val meta = player.mediaMetadata
        val next = Now(
            id = item.mediaId,
            title = meta.title?.toString().orEmpty(),
            artist = meta.artist?.toString().orEmpty(),
            cover = ArtProvider.source(meta.artworkUri),
            device = device(context),
            playing = player.isPlaying,
            positionMs = player.currentPosition.coerceAtLeast(0),
            at = SystemClock.elapsedRealtime(),
            durationMs = player.duration.takeIf { it > 0 } ?: 0,
        )
        val before = now
        if (before == null || before.id != next.id || before.title != next.title || before.artist != next.artist ||
            before.cover != next.cover || before.playing != next.playing || before.device != next.device
        ) {
            now = next
            refresh(context)
        } else if (kotlin.math.abs(before.position() - next.positionMs) > 1500 || before.durationMs != next.durationMs) {
            // Sought, or the length came: the bar moves now.
            now = next
            moving(context)
        }
    }

    /** The device the music plays on, as the car shows it (CoverPlayer):
     *  the Tonearm Connect device or the Cast device this phone controls,
     *  else this phone. */
    private fun device(context: Context): String = runCatching {
        val core = context.tonearmCore
        val playback = core.playback()
        if (playback.connect && playback.party.startsWith("Playing on ")) return playback.party.removePrefix("Playing on ")
        if (core.casting()) {
            val cast = core.castState()
            cast.devices.getOrNull(cast.active)?.name?.let { return it }
        }
        "This phone"
    }.getOrDefault("This phone")

    /** The screen came on, or Tonearm was left: the bar moves on again. */
    fun screenOn(context: Context) {
        if (now != null) main.post { moving(context.applicationContext) }
    }

    /** The playback service went away: the widgets keep the song, paused. */
    fun stopped(context: Context) {
        now = now?.let { it.copy(playing = false, positionMs = it.position(), at = SystemClock.elapsedRealtime()) }
        main.removeCallbacks(tick)
        refresh(context)
    }

    /** Draws every widget in full. */
    fun refresh(context: Context) {
        val app = context.applicationContext
        main.post { draw(app) }
    }

    private fun ids(context: Context): IntArray =
        AppWidgetManager.getInstance(context).getAppWidgetIds(ComponentName(context, NowPlayingWidget::class.java))

    private fun draw(context: Context) {
        val ids = ids(context)
        if (ids.isEmpty()) {
            main.removeCallbacks(tick)
            return
        }
        val shown = now ?: fromCore(context)
        shown?.cover?.let { want(context, it) }
        val manager = AppWidgetManager.getInstance(context)
        for (id in ids) {
            manager.updateAppWidget(id, views(context, manager, id, shown))
        }
        moving(context)
    }

    /** Nothing heard from the player yet (the widget just placed, or the
     *  app not running): what the core last played. */
    private fun fromCore(context: Context): Now? = runCatching {
        val core = context.tonearmCore
        val song = core.nowPlaying() ?: return null
        val p = core.playback()
        Now(song.videoId, song.title, song.artist, song.cover.ifEmpty { null }, device(context), false,
            p.positionMs.toLong(), SystemClock.elapsedRealtime(), p.durationMs.toLong())
    }.getOrNull()

    /** Fetches the cover off the main thread, and draws again once it has come. */
    private fun want(context: Context, cover: String) {
        if (art?.first == cover || artLoading == cover) return
        artLoading = cover
        work.execute {
            val bitmap = runCatching { loadArt(context, cover) }.getOrNull()
            main.post {
                artLoading = null
                art = cover to bitmap
                if (now?.cover == cover || now == null) draw(context)
            }
        }
    }

    /** The cover, small enough to send to the launcher. */
    private fun loadArt(context: Context, cover: String): Bitmap? {
        val file = ArtProvider.file(context, cover)
        val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
        BitmapFactory.decodeFile(file.path, bounds)
        var sample = 1
        while (bounds.outWidth / (sample * 2) >= 480) sample *= 2
        return BitmapFactory.decodeFile(file.path, BitmapFactory.Options().apply { inSampleSize = sample })
            ?.let { trimFrame(cover, it) }
    }

    /** What a widget of this size and these settings shows. */
    private data class Fit(val song: Boolean, val artist: Boolean, val device: Boolean, val progress: Boolean, val controls: Boolean)

    /** How much larger the widget's words are than at the normal text size:
     *  up to 1.3, as past that they pushed its buttons off its foot. */
    private fun scale(context: Context) = context.resources.configuration.fontScale.coerceAtMost(1.3f)

    private fun fit(context: Context, manager: AppWidgetManager, id: Int): Fit {
        val scale = scale(context).coerceAtLeast(1f)
        fun line(dp: Int) = (dp * scale).toInt()
        val parts = WidgetParts.of(context, id)
        val options = manager.getAppWidgetOptions(id)
        // Upright, the widget is its minimum width and maximum height.
        val height = options.getInt(AppWidgetManager.OPTION_APPWIDGET_MAX_HEIGHT, 0).takeIf { it > 0 } ?: 180
        // What each part needs, in dp: what doesn't fit goes, the device first.
        var room = height - 26
        val controls = parts.controls && room >= 52
        if (controls) room -= 52
        val song = parts.song && room >= line(20)
        if (song) room -= line(20)
        val artist = song && room >= line(18)
        if (artist) room -= line(18)
        val progress = parts.progress && room >= 14
        if (progress) room -= 14
        val device = parts.device && room >= line(18)
        return Fit(song, artist, device, progress, controls)
    }

    private fun views(context: Context, manager: AppWidgetManager, id: Int, shown: Now?): RemoteViews {
        val fit = fit(context, manager, id)
        val views = RemoteViews(context.packageName, R.layout.widget_now_playing)
        val bitmap = art?.takeIf { it.first == shown?.cover }?.second
        if (bitmap != null) {
            views.setImageViewBitmap(R.id.widget_art, bitmap)
            views.setViewVisibility(R.id.widget_art, View.VISIBLE)
        } else {
            views.setViewVisibility(R.id.widget_art, View.INVISIBLE)
        }
        views.setTextViewText(R.id.widget_device, "Playing on ${shown?.device ?: "This phone"}")
        views.setTextViewText(R.id.widget_title, shown?.title?.ifEmpty { null } ?: "Tonearm")
        views.setTextViewText(R.id.widget_artist, if (shown == null) "Nothing playing" else shown.artist)
        for ((text, size) in listOf(R.id.widget_title to 15f, R.id.widget_artist to 13f, R.id.widget_device to 12f)) {
            views.setTextViewTextSize(text, android.util.TypedValue.COMPLEX_UNIT_DIP, size * scale(context))
        }
        views.setViewVisibility(R.id.widget_device, if (fit.device && shown != null) View.VISIBLE else View.GONE)
        views.setViewVisibility(R.id.widget_title, if (fit.song) View.VISIBLE else View.GONE)
        views.setViewVisibility(R.id.widget_artist, if (fit.artist) View.VISIBLE else View.GONE)
        views.setViewVisibility(R.id.widget_progress, if (fit.progress && shown != null) View.VISIBLE else View.GONE)
        views.setViewVisibility(R.id.widget_controls, if (fit.controls) View.VISIBLE else View.GONE)
        fillProgress(views, fit, shown)
        val playing = shown?.playing == true
        views.setImageViewResource(R.id.widget_play, if (playing) R.drawable.ic_widget_pause else R.drawable.ic_widget_play)
        views.setContentDescription(R.id.widget_play, if (playing) "Pause" else "Play")
        views.setOnClickPendingIntent(R.id.widget_play, button(context, KeyEvent.KEYCODE_MEDIA_PLAY_PAUSE))
        views.setOnClickPendingIntent(R.id.widget_next, button(context, KeyEvent.KEYCODE_MEDIA_NEXT))
        views.setOnClickPendingIntent(R.id.widget_previous, button(context, KeyEvent.KEYCODE_MEDIA_PREVIOUS))
        views.setOnClickPendingIntent(
            android.R.id.background,
            PendingIntent.getActivity(
                context, 0,
                Intent(context, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_NEW_TASK),
                PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
            ),
        )
        return views
    }

    /** The progress bar, as it is now. */
    private fun fillProgress(views: RemoteViews, fit: Fit, shown: Now?) {
        if (shown != null && fit.progress) {
            val progress = if (shown.durationMs > 0) (shown.position() * 1000 / shown.durationMs).toInt().coerceIn(0, 1000) else 0
            views.setProgressBar(R.id.widget_progress, 1000, progress, false)
        }
    }

    /** A widget button: the media key, to the playback service, which plays
     *  on (or picks up the queue left) as headphone buttons do. */
    private fun button(context: Context, key: Int): PendingIntent =
        PendingIntent.getForegroundService(
            context, key,
            Intent(Intent.ACTION_MEDIA_BUTTON)
                .setClass(context, PlaybackService::class.java)
                .putExtra(Intent.EXTRA_KEY_EVENT, KeyEvent(KeyEvent.ACTION_DOWN, key)),
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
        )

    /** Moves the progress bar on while it plays with the screen on, and at once now. */
    private fun moving(context: Context) {
        main.removeCallbacks(tick)
        appContext = context.applicationContext
        tick()
    }

    private fun tick() {
        val context = appContext ?: return
        val shown = now ?: return
        val ids = ids(context)
        if (ids.isEmpty()) return
        val manager = AppWidgetManager.getInstance(context)
        val fits = ids.map { fit(context, manager, it) }
        if (fits.none { it.progress }) return
        for ((i, id) in ids.withIndex()) {
            val views = RemoteViews(context.packageName, R.layout.widget_now_playing)
            fillProgress(views, fits[i], shown)
            manager.partiallyUpdateAppWidget(id, views)
        }
        val screenOn = (context.getSystemService(Context.POWER_SERVICE) as PowerManager).isInteractive
        // With Tonearm in front the home screen is hidden: the bar waits,
        // and catches up when the app is left.
        if (shown.playing && screenOn && !AppVisible.on) main.postDelayed(tick, 1000)
    }
}
