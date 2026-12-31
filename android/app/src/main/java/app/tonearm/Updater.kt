package app.tonearm

import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.pm.PackageInstaller
import android.os.Build
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import kotlinx.coroutines.launch
import uniffi.tonearm_android.downloadUpdate
import uniffi.tonearm_android.updateAvailable
import uniffi.tonearm_android.updateIsHere
import uniffi.tonearm_android.updateProgress
import java.io.File

/**
 * The app's own updates, from the GitHub releases page like the desktop's.
 * The core finds and downloads the latest release's APK (checked against
 * GitHub's SHA-256); Android's installer puts it in place. The first time,
 * Android asks to let Tonearm install apps and to confirm; the app then
 * restarts on the new version. None of that needs the core started, so the
 * page for a Tonearm that keeps closing (Rescue.kt) uses it too.
 *
 * On Wi-Fi a new version also downloads by itself, as the app opens or with
 * it closed ([DownloadsJob]), and then waits as Ready: installing closes the
 * app and its music, so only a tap does that.
 *
 * `check`, `opened` and `fetch` block on the network: run them off the main
 * thread.
 */
object Updater {
    sealed interface State {
        data object Idle : State
        data object Checking : State
        data object Downloading : State
        data object Ready : State
        data object Installing : State
        data class Failed(val message: String) : State
    }

    var state by mutableStateOf<State>(State.Idle)
        private set

    /** The newer version found, or null when this one is the latest (or unchecked). */
    var available by mutableStateOf<String?>(null)
        private set

    /** The newer version's release notes, in Markdown. */
    var notes by mutableStateOf("")
        private set

    /** The newer version's download size in bytes, 0 when not known. */
    var size by mutableStateOf(0L)
        private set

    /** When the newer version came out, `2026-11-29`, or empty. */
    var date by mutableStateOf("")
        private set

    /** How far the download has got, 0 to 1, or -1 while its size isn't known. */
    var progress by mutableFloatStateOf(-1f)
        private set

    /** Set when a check asked for by hand found this is the latest version. */
    var upToDate by mutableStateOf(false)
        private set

    /** Set when a check finds a version the person hasn't been told about. */
    var announce: String? = null

    /** Whether the dialog about the new version shows: its notes, and
     *  Download now or Remind me later. */
    var prompt by mutableStateOf(false)

    private fun file(context: Context) = File(context.cacheDir, "update.apk")

    /** Downloads the update in the background, where it outlives the page or
     *  dialog it was started from, or installs one that is Ready. Once
     *  downloaded it installs at once with the dialog still open, or where
     *  `install` says so, and is Ready otherwise. */
    fun start(context: Context, install: Boolean = false) {
        if (state is State.Downloading || state is State.Installing) return
        val app = context.applicationContext
        val now = install || state is State.Ready
        progress = -1f
        state = State.Downloading
        Prefs.scope.launch {
            if (!download(app)) return@launch
            if (now || (prompt && AppVisible.on)) install(app) else ready(app)
        }
        if (answers == InstallResult::class.java) DownloadService.start(app)
    }

    /** Whether a new version downloads by itself now. */
    private fun byItself(context: Context) = context.tonearmCore.autoUpdates() && !isMetered(context)

    /** The app opened: looks for a new version, and tells of one, once it is
     *  downloaded where it does that by itself. */
    fun opened(context: Context) {
        check(context)
        when {
            available == null || state.busy -> return
            state is State.Ready || !byItself(context) -> if (announce != null) prompt = true
            // Held up by the service, as the app may be left meanwhile.
            else -> if (!fetch(context) { DownloadService.start(context) } && AppVisible.on) prompt = true
        }
        announce = null
    }

    /** Downloads the version last found, to wait until it is asked for. */
    private fun fetch(context: Context, begun: () -> Unit = {}): Boolean {
        progress = -1f
        state = State.Downloading
        begun()
        val got = download(context)
        if (got) ready(context) else state = State.Idle
        return got
    }

    /** With the app closed, from [DownloadsJob]. */
    fun fetchClosed(context: Context) {
        if (!byItself(context)) return
        check(context)
        if (available != null && state is State.Idle) fetch(context)
    }

    private fun ready(context: Context) {
        state = State.Ready
        val manager = context.getSystemService(NotificationManager::class.java)
        manager.createNotificationChannel(NotificationChannel(CHANNEL, "Updates", NotificationManager.IMPORTANCE_LOW))
        val open = PendingIntent.getActivity(
            context, 4,
            Intent(context, MainActivity::class.java).putExtra(SHOW, true).addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP),
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
        )
        manager.notify(
            NOTE,
            android.app.Notification.Builder(context, CHANNEL)
                .setSmallIcon(R.drawable.ic_notification)
                .setContentTitle(updateStatus())
                .setContentText("Tap to see what's new")
                .setAutoCancel(true)
                .setContentIntent(open)
                .build(),
        )
    }

    private const val CHANNEL = "updates"
    private const val NOTE = 4
    /** On the intent the notification opens the app with. */
    const val SHOW = "show_update"

    /** What hears Android's answer to an install, in this process. */
    internal var answers: Class<out InstallResult> = InstallResult::class.java

    /** Android's question before an install, kept while the app is away,
     *  when it may not be shown. */
    private var question: Intent? = null

    internal fun ask(context: Context, confirm: Intent) {
        question = confirm.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        if (AppVisible.on) showQuestion(context)
    }

    /** The app is on screen: asks what waited for it. */
    fun showQuestion(context: Context) {
        question?.let { runCatching { context.startActivity(it) } }
        question = null
    }

    /** Reads the download's progress from the core while it downloads. */
    private suspend fun followProgress() {
        while (state is State.Downloading) {
            progress = runCatching { updateProgress() }.getOrDefault(-1f)
            kotlinx.coroutines.delay(100)
        }
    }

    /** This app's version name. */
    fun current(context: Context): String =
        runCatching { context.packageManager.getPackageInfo(context.packageName, 0).versionName }.getOrNull() ?: ""

    /** Looks for a newer release. Quiet when it can't reach GitHub. */
    fun check(context: Context, quiet: Boolean = true) {
        // Google Play updates its own build.
        if (!BuildConfig.SELF_UPDATES) return
        if (state is State.Checking || state is State.Downloading || state is State.Installing) return
        state = State.Checking
        upToDate = false
        try {
            val update = updateAvailable(previewAs ?: current(context))
            if (update != null) {
                if (available != update.version) announce = update.version
                available = update.version
                notes = update.notes
                size = update.size.toLong()
                date = update.date
            } else {
                available = null
                notes = ""
                upToDate = !quiet
                file(context).delete()
            }
            state = resting(context)
        } catch (e: Exception) {
            state = if (quiet) State.Idle else State.Failed(e.message ?: "Couldn't check for updates")
        }
    }

    private var previewAs: String? = null

    /** Shows the new-version dialog for the latest release even when this
     *  version is as new, to see how it looks: started from adb with
     *  `am start -n app.tonearm/.MainActivity --ez preview_update true`. */
    fun preview(context: Context) {
        // Every check until the app closes, so the one the app makes as it
        // opens doesn't take the preview away again.
        previewAs = "0.0.0"
        Prefs.scope.launch {
            kotlinx.coroutines.withContext(kotlinx.coroutines.Dispatchers.IO) {
                while (state.busy) kotlinx.coroutines.delay(100)
                check(context)
            }
            announce = null
            if (available != null) prompt = true
        }
    }

    /** Downloads the update, unless it is here already. */
    private fun download(context: Context): Boolean {
        Prefs.scope.launch { followProgress() }
        return try {
            downloadUpdate(file(context).absolutePath)
            true
        } catch (e: Exception) {
            state = State.Failed(e.message ?: "Couldn't download the update")
            false
        }
    }

    /** Hands the update to Android's installer. */
    private fun install(context: Context) {
        try {
            state = State.Installing
            context.getSystemService(NotificationManager::class.java).cancel(NOTE)
            val file = file(context)
            val installer = context.packageManager.packageInstaller
            val params = PackageInstaller.SessionParams(PackageInstaller.SessionParams.MODE_FULL_INSTALL)
            // An update of an app this installer put there needs no tap
            // after the first time, where Android allows it.
            if (Build.VERSION.SDK_INT >= 31) {
                params.setRequireUserAction(PackageInstaller.SessionParams.USER_ACTION_NOT_REQUIRED)
            }
            val id = installer.createSession(params)
            installer.openSession(id).use { session ->
                file.inputStream().use { input ->
                    session.openWrite("tonearm", 0, file.length()).use { output ->
                        input.copyTo(output)
                        session.fsync(output)
                    }
                }
                val result = PendingIntent.getBroadcast(
                    context,
                    id,
                    Intent(context, answers).setPackage(context.packageName),
                    PendingIntent.FLAG_MUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
                )
                session.commit(result.intentSender)
            }
        } catch (e: Exception) {
            state = State.Failed(e.message ?: "Couldn't install the update")
        }
    }

    internal fun failed(message: String) { state = State.Failed(message) }
    /** The install ended without one: said no to, perhaps. */
    internal fun ended(context: Context) { state = resting(context) }

    /** With nothing under way: whether the version found is here. */
    private fun resting(context: Context): State =
        if (available != null && updateIsHere(file(context).absolutePath)) State.Ready else State.Idle
}

/** Android's answer to an install: it may need the person's say first. */
open class InstallResult : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        when (intent.getIntExtra(PackageInstaller.EXTRA_STATUS, PackageInstaller.STATUS_FAILURE)) {
            PackageInstaller.STATUS_PENDING_USER_ACTION -> {
                @Suppress("DEPRECATION")
                val confirm = intent.getParcelableExtra<Intent>(Intent.EXTRA_INTENT)
                if (confirm != null) Updater.ask(context, confirm)
            }
            // The app is replaced and restarted on success; nothing to show.
            PackageInstaller.STATUS_SUCCESS, PackageInstaller.STATUS_FAILURE_ABORTED -> {
                val waits = goAsync()
                Prefs.scope.launch {
                    Updater.ended(context.applicationContext)
                    waits.finish()
                }
            }
            else -> Updater.failed(
                when (intent.getIntExtra(PackageInstaller.EXTRA_STATUS, PackageInstaller.STATUS_FAILURE)) {
                    PackageInstaller.STATUS_FAILURE_STORAGE -> "There isn't enough room on this phone for the update."
                    PackageInstaller.STATUS_FAILURE_BLOCKED -> "This phone blocked the update."
                    PackageInstaller.STATUS_FAILURE_CONFLICT, PackageInstaller.STATUS_FAILURE_INCOMPATIBLE ->
                        "This update can't go over the Tonearm that is installed."
                    else -> "Couldn't install the update. Try again."
                }.also { android.util.Log.w("Tonearm", "update: ${intent.getStringExtra(PackageInstaller.EXTRA_STATUS_MESSAGE)}") },
            )
        }
    }
}
