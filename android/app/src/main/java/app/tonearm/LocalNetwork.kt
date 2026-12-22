package app.tonearm

import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.provider.Settings
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.core.content.ContextCompat

/**
 * Whether the app may reach devices on the home network, which Android 17
 * asks the user: speakers and TVs to cast to, and a computer sharing its
 * songs. Asked when one of those is wanted, never as the app opens.
 */
object LocalNetwork {
    const val PERMISSION = "android.permission.ACCESS_LOCAL_NETWORK"

    var allowed by mutableStateOf(true)
        private set

    fun refresh(context: Context) {
        allowed = Build.VERSION.SDK_INT < 37 ||
            ContextCompat.checkSelfPermission(context, PERMISSION) == PackageManager.PERMISSION_GRANTED
    }

    /** The app's page in Android's settings, where a no can be changed. */
    fun openSettings(context: Context) {
        context.startActivity(
            Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.fromParts("package", context.packageName, null)),
        )
    }
}
