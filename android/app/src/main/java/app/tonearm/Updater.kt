package app.tonearm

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
import uniffi.tonearm_android.Tonearm as Core
import java.io.File

/**
 * The app's own updates, from the GitHub releases page like the desktop's.
 * The core finds and downloads the latest release's APK (checked against
 * GitHub's SHA-256); Android's installer puts it in place. The first time,
 * Android asks to let Tonearm install apps and to confirm; the app then
 * restarts on the new version.
 *
 * `check` and `install` block on the network: run them off the main thread.
 */
object Updater {
    sealed interface State {
        data object Idle : State
        data object Checking : State
        data object Downloading : State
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

    /** Starts the update in the background, where it outlives the page or
     *  dialog it was started from. */
    fun start(core: Core, context: Context) {
        Prefs.scope.launch { install(core, context) }
    }

    /** Reads the download's progress from the core while it downloads. */
    private suspend fun followProgress(core: Core) {
        while (state is State.Downloading) {
            progress = runCatching { core.updateProgress() }.getOrDefault(-1f)
            kotlinx.coroutines.delay(100)
        }
    }

    /** This app's version name. */
    fun current(context: Context): String =
        runCatching { context.packageManager.getPackageInfo(context.packageName, 0).versionName }.getOrNull() ?: ""

    /** Looks for a newer release. Quiet when it can't reach GitHub. */
    fun check(core: Core, context: Context, quiet: Boolean = true) {
        // Google Play updates its own build.
        if (!BuildConfig.SELF_UPDATES) return
        if (state is State.Checking || state is State.Downloading || state is State.Installing) return
        state = State.Checking
        upToDate = false
        try {
            val update = core.updateAvailable(previewAs ?: current(context))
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
            }
            state = State.Idle
        } catch (e: Exception) {
            state = if (quiet) State.Idle else State.Failed(e.message ?: "Couldn't check for updates")
        }
    }

    private var previewAs: String? = null

    /** Shows the new-version dialog for the latest release even when this
     *  version is as new, to see how it looks: started from adb with
     *  `am start -n app.tonearm/.MainActivity --ez preview_update true`. */
    fun preview(core: Core, context: Context) {
        // Every check until the app closes, so the one the app makes as it
        // opens doesn't take the preview away again.
        previewAs = "0.0.0"
        Prefs.scope.launch {
            kotlinx.coroutines.withContext(kotlinx.coroutines.Dispatchers.IO) {
                while (state.busy) kotlinx.coroutines.delay(100)
                check(core, context)
            }
            announce = null
            if (available != null) prompt = true
        }
    }

    /** Downloads the update and hands it to Android's installer. */
    fun install(core: Core, context: Context) {
        if (state is State.Downloading || state is State.Installing) return
        progress = -1f
        state = State.Downloading
        Prefs.scope.launch { followProgress(core) }
        try {
            val file = File(context.cacheDir, "update.apk")
            core.downloadUpdate(file.absolutePath)
            state = State.Installing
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
                    Intent(context, InstallResult::class.java).setPackage(context.packageName),
                    PendingIntent.FLAG_MUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
                )
                session.commit(result.intentSender)
            }
        } catch (e: Exception) {
            state = State.Failed(e.message ?: "Couldn't install the update")
        }
    }

    internal fun failed(message: String) { state = State.Failed(message) }
    internal fun idle() { state = State.Idle }
}

/** Android's answer to an install: it may need the person's say first. */
class InstallResult : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        when (intent.getIntExtra(PackageInstaller.EXTRA_STATUS, PackageInstaller.STATUS_FAILURE)) {
            PackageInstaller.STATUS_PENDING_USER_ACTION -> {
                @Suppress("DEPRECATION")
                val confirm = intent.getParcelableExtra<Intent>(Intent.EXTRA_INTENT)
                if (confirm != null) context.startActivity(confirm.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
            }
            // The app is replaced and restarted on success; nothing to show.
            PackageInstaller.STATUS_SUCCESS -> Updater.idle()
            PackageInstaller.STATUS_FAILURE_ABORTED -> Updater.idle()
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
