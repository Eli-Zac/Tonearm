package androidx.mediarouter.media

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent

/**
 * Does nothing: Android and Samsung look for a receiver of exactly this name,
 * AndroidX MediaRouter's, to tell that an app's playback can be moved from the
 * phone's media controls. Tonearm moves it itself (ConnectRoutes).
 */
class MediaTransferReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {}
}
