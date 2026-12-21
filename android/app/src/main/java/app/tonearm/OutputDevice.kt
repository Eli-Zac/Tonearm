package app.tonearm

import android.content.Context
import android.media.AudioAttributes
import android.media.AudioDeviceCallback
import android.media.AudioDeviceInfo
import android.media.AudioManager
import android.os.Build
import android.os.Handler
import android.os.Looper
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.platform.LocalContext

/** Where the phone's music is heard, when it isn't its own speaker: the
 *  mini player names it on its second line, as Spotify's does. */
data class OutputDevice(val name: String, val bluetooth: Boolean)

/** The phone's audio output as it changes: Bluetooth or wired headphones,
 *  or null for the phone's own speaker. */
@Composable
fun rememberOutputDevice(): OutputDevice? {
    val context = LocalContext.current
    val audio = remember { context.getSystemService(Context.AUDIO_SERVICE) as AudioManager }
    var device by remember { mutableStateOf(outputOf(audio)) }
    DisposableEffect(audio) {
        val callback = object : AudioDeviceCallback() {
            override fun onAudioDevicesAdded(added: Array<out AudioDeviceInfo>?) { device = outputOf(audio) }
            override fun onAudioDevicesRemoved(removed: Array<out AudioDeviceInfo>?) { device = outputOf(audio) }
        }
        audio.registerAudioDeviceCallback(callback, Handler(Looper.getMainLooper()))
        onDispose { audio.unregisterAudioDeviceCallback(callback) }
    }
    return device
}

/** The phone's audio output now, as [rememberOutputDevice] follows it. */
fun currentOutput(context: Context): OutputDevice? =
    outputOf(context.getSystemService(Context.AUDIO_SERVICE) as AudioManager)

private val BLUETOOTH = setOf(
    AudioDeviceInfo.TYPE_BLUETOOTH_A2DP,
    AudioDeviceInfo.TYPE_BLUETOOTH_SCO,
) + if (Build.VERSION.SDK_INT >= 31) setOf(AudioDeviceInfo.TYPE_BLE_HEADSET, AudioDeviceInfo.TYPE_BLE_SPEAKER) else emptySet()

private val WIRED = setOf(
    AudioDeviceInfo.TYPE_WIRED_HEADPHONES,
    AudioDeviceInfo.TYPE_WIRED_HEADSET,
    AudioDeviceInfo.TYPE_USB_HEADSET,
    AudioDeviceInfo.TYPE_USB_DEVICE,
)

private fun outputOf(audio: AudioManager): OutputDevice? {
    // Where media goes now, as the system routes it (Android 13 on);
    // before that, the headphones plugged in or paired, as media takes them.
    val routed: List<AudioDeviceInfo> = if (Build.VERSION.SDK_INT >= 33) {
        val media = AudioAttributes.Builder().setUsage(AudioAttributes.USAGE_MEDIA).build()
        runCatching { audio.getAudioDevicesForAttributes(media) }.getOrDefault(emptyList())
    } else {
        audio.getDevices(AudioManager.GET_DEVICES_OUTPUTS).toList()
    }
    val found = routed.firstOrNull { it.type in BLUETOOTH } ?: routed.firstOrNull { it.type in WIRED } ?: return null
    val bluetooth = found.type in BLUETOOTH
    val name = found.productName?.toString()?.trim().orEmpty()
        .takeIf { it.isNotEmpty() && it != Build.MODEL } ?: if (bluetooth) "Bluetooth" else "Headphones"
    return OutputDevice(name, bluetooth)
}
