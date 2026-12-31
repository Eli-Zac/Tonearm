package app.tonearm

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.os.Build
import android.os.Handler
import android.os.IBinder
import android.os.HandlerThread
import android.os.Process

/**
 * Keeps the app alive while songs download, so leaving the app or turning
 * the screen off doesn't cut an album off half way. The downloading itself
 * is the core's; this only holds the process in the foreground, with a
 * notification of how far it has got, and stops once nothing is queued.
 */
class DownloadService : Service() {
    /** Off the main thread: a long queue takes a while to read. */
    private val thread = HandlerThread("download-notes", Process.THREAD_PRIORITY_BACKGROUND).apply { start() }
    private val worker = Handler(thread.looper)
    @Volatile private var gone = false
    private var done = 0
    private var total = 0
    private var seen = 0uL

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        if (intent?.action == CANCEL) tonearmCore.cancelDownloads()
        val notification = notification(0, 0f, "Getting ready")
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            startForeground(ID, notification, ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC)
        } else {
            startForeground(ID, notification)
        }
        worker.removeCallbacks(tick)
        worker.post(tick)
        return START_NOT_STICKY
    }

    /** Checks the queue once a second: the notification follows it, and
     *  the service ends once it is empty. */
    private val tick = object : Runnable {
        override fun run() {
            val core = tonearmCore
            val version = core.downloadsVersion()
            if (version != seen) {
                seen = version
                val marks = core.downloadMarks()
                // Those waiting for Wi-Fi go on by themselves once it is there.
                val left = marks.busy.size + marks.finding.toInt()
                if (left == 0 || marks.waiting.isNotEmpty()) {
                    stopForeground(STOP_FOREGROUND_REMOVE)
                    stopSelf()
                    return
                }
                // A batch grows as more is asked for; it counts what has
                // landed since this service started.
                if (left + done > total) total = left + done
                done = total - left
                val first = marks.busy.firstOrNull()
                // Closed meanwhile, it would leave a notification behind.
                if (gone) return
                getSystemService(NotificationManager::class.java)
                    .notify(ID, notification(left, first?.progress ?: 0f, first?.let { core.downloadTitle(it.videoId) } ?: "Finding songs"))
            }
            worker.postDelayed(this, 1000)
        }
    }

    private fun notification(left: Int, progress: Float, title: String): Notification {
        val manager = getSystemService(NotificationManager::class.java)
        manager.createNotificationChannel(
            NotificationChannel(CHANNEL, "Downloads", NotificationManager.IMPORTANCE_LOW),
        )
        val open = PendingIntent.getActivity(
            this, 1,
            Intent(this, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP),
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
        )
        val cancel = PendingIntent.getService(
            this, 2, Intent(this, DownloadService::class.java).setAction(CANCEL), PendingIntent.FLAG_IMMUTABLE,
        )
        // The whole batch's progress, the song on its way counted in part.
        val whole = if (total > 0) ((done + progress) / total * 1000).toInt() else 0
        return Notification.Builder(this, CHANNEL)
            .setSmallIcon(R.drawable.ic_notification)
            .setContentTitle(if (left <= 1) "Downloading" else "Downloading $left songs")
            .setContentText(title)
            .setProgress(1000, whole, total == 0)
            .setOngoing(true)
            .setOnlyAlertOnce(true)
            .setContentIntent(open)
            .addAction(Notification.Action.Builder(null, "Cancel", cancel).build())
            .build()
    }

    override fun onDestroy() {
        gone = true
        worker.removeCallbacks(tick)
        thread.quitSafely()
        super.onDestroy()
    }

    companion object {
        private const val ID = 2
        private const val CHANNEL = "downloads"
        private const val CANCEL = "app.tonearm.CANCEL_DOWNLOADS"

        /** Starts holding the app up while downloads run. Called with the
         *  app on screen, which Android requires for a foreground start. */
        fun start(context: Context) {
            runCatching { context.startForegroundService(Intent(context, DownloadService::class.java)) }
        }
    }
}
