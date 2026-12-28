package app.tonearm

import android.app.Application
import coil3.ImageLoader
import coil3.PlatformContext
import coil3.SingletonImageLoader
import android.os.Build
import android.provider.Settings
import uniffi.tonearm_android.Tonearm

/** Starts the Rust core once for the whole app. The playback service and
 *  the screens share it: the service can start without the screen, from a
 *  headphone button or the lock screen. */
class TonearmApp : Application(), SingletonImageLoader.Factory {
    /** The one image loader every cover on screen comes through. */
    override fun newImageLoader(context: PlatformContext): ImageLoader =
        ImageLoader.Builder(context).components { add(FullStorage(context)); add(GoneCovers()); add(TrimFrames()) }.build()

    val core: Tonearm by lazy {
        TonearmNative.init(this)
        // Before the core starts: it finds Discord's library already loaded.
        DiscordHost.install(this)
        Tonearm(filesDir.absolutePath).also {
            // How the account's device list names this phone: the name the
            // user gave it in Settings, and its make and model.
            val name = runCatching { Settings.Global.getString(contentResolver, "device_name") }.getOrNull().orEmpty()
            val maker = Build.MANUFACTURER.replaceFirstChar { c -> c.uppercase() }
            it.accountSetDevice(name, if (Build.MODEL.startsWith(maker, ignoreCase = true)) Build.MODEL else "$maker ${Build.MODEL}")
            it.accountSetAppVersion(packageManager.getPackageInfo(packageName, 0).versionName.orEmpty())
        }
    }
}

/** The app's one core, from any context: a screen's, a widget's, a service's. */
val android.content.Context.tonearmCore: Tonearm
    get() = (applicationContext as TonearmApp).core
