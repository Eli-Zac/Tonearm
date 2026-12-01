package app.tonearm

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.media.AudioDeviceCallback
import android.media.AudioDeviceInfo
import android.media.AudioManager
import android.net.Uri
import android.os.Build
import android.os.Handler
import android.os.Looper
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.platform.LocalContext
import androidx.core.content.ContextCompat
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

// Whether the phone is on Android Auto, as androidx.car.app's CarConnection
// reads it: Android Auto's own provider says how the car is connected, and
// its broadcast says when that changes. Asked directly, as the rest of the
// car app library isn't needed.
private const val AUTHORITY = "androidx.car.app.connection"
private const val COLUMN = "CarConnectionState"
private const val CHANGED = "androidx.car.app.connection.action.CAR_CONNECTION_UPDATED"
/** Android Auto on the car's screen (1 is a car running Android itself). */
private const val PROJECTION = 2

private fun onAndroidAuto(context: Context): Boolean = runCatching {
    context.contentResolver.query(Uri.parse("content://$AUTHORITY"), arrayOf(COLUMN), null, null, null)?.use { c ->
        c.moveToFirst() && c.getInt(c.getColumnIndexOrThrow(COLUMN)) == PROJECTION
    } ?: false
}.getOrDefault(false)

private val CAR_BLUETOOTH = setOf(AudioDeviceInfo.TYPE_BLUETOOTH_A2DP, AudioDeviceInfo.TYPE_BLUETOOTH_SCO)

/** The car's name: Android Auto doesn't say, but the phone stays paired to
 *  the car over Bluetooth (for calls), and the audio system names that,
 *  with no permission needed. */
private fun carName(audio: AudioManager): String? =
    audio.getDevices(AudioManager.GET_DEVICES_OUTPUTS)
        .filter { it.type in CAR_BLUETOOTH }
        .map { it.productName?.toString()?.trim().orEmpty() }
        .firstOrNull { it.isNotEmpty() && it != Build.MODEL }

/** While the phone is on Android Auto, the car's name for the mini player
 *  ("Android Auto" when it can't be told); null otherwise. */
@Composable
fun rememberCar(): String? {
    val context = LocalContext.current
    val audio = remember { context.getSystemService(Context.AUDIO_SERVICE) as AudioManager }
    val scope = rememberCoroutineScope()
    var connected by remember { mutableStateOf(false) }
    var name by remember { mutableStateOf(carName(audio)) }
    DisposableEffect(context) {
        fun check() {
            scope.launch { connected = withContext(Dispatchers.IO) { onAndroidAuto(context) } }
        }
        val receiver = object : BroadcastReceiver() {
            override fun onReceive(c: Context?, intent: Intent?) = check()
        }
        // Android Auto sends it, so it comes from outside the app.
        ContextCompat.registerReceiver(context, receiver, IntentFilter(CHANGED), ContextCompat.RECEIVER_EXPORTED)
        val devices = object : AudioDeviceCallback() {
            override fun onAudioDevicesAdded(added: Array<out AudioDeviceInfo>?) { name = carName(audio) }
            override fun onAudioDevicesRemoved(removed: Array<out AudioDeviceInfo>?) { name = carName(audio) }
        }
        audio.registerAudioDeviceCallback(devices, Handler(Looper.getMainLooper()))
        check()
        onDispose {
            context.unregisterReceiver(receiver)
            audio.unregisterAudioDeviceCallback(devices)
        }
    }
    return if (connected) name ?: "Android Auto" else null
}
