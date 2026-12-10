package app.tonearm

import android.app.Activity
import android.content.Context
import android.os.Build
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue

/**
 * Smooth motion: asks for the screen's fastest refresh rate while Tonearm is
 * in front, even where Android would save power with a slower one. Android
 * still has the last word (when the phone is hot, say). On this phone only.
 */
object SmoothMotion {
    private const val PREFS = "display"
    private const val KEY = "smooth_motion"
    var on by mutableStateOf(false)
        private set
    private var loaded = false

    fun load(context: Context) {
        if (loaded) return
        loaded = true
        on = context.getSharedPreferences(PREFS, Context.MODE_PRIVATE).getBoolean(KEY, false)
    }

    fun set(activity: Activity, value: Boolean) {
        on = value
        activity.getSharedPreferences(PREFS, Context.MODE_PRIVATE).edit().putBoolean(KEY, value).apply()
        apply(activity)
    }

    /** Puts the setting on the activity's window. */
    fun apply(activity: Activity) {
        load(activity)
        val window = activity.window
        @Suppress("DEPRECATION")
        val display = activity.windowManager.defaultDisplay
        val current = display.mode
        // The fastest mode at the screen's present resolution.
        val fastest = display.supportedModes
            .filter { it.physicalWidth == current.physicalWidth && it.physicalHeight == current.physicalHeight }
            .maxByOrNull { it.refreshRate }
        window.attributes = window.attributes.apply {
            preferredDisplayModeId = if (on && fastest != null) fastest.modeId else 0
            preferredRefreshRate = if (on && fastest != null) fastest.refreshRate else 0f
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.VANILLA_ICE_CREAM) {
            // Off, Android may slow the screen to save power; on, it is asked not to.
            window.setFrameRatePowerSavingsBalanced(!on)
        }
    }
}
