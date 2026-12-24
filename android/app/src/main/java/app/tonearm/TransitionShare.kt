package app.tonearm

import android.content.ClipData
import android.content.Context
import android.content.Intent
import androidx.core.content.FileProvider
import java.io.File

/** Android's share sheet: a transition's link (docs/transition-share.md) or
 *  another the core made, or a picture. */
object TransitionShare {
    /** The link's share sheet. Started from the app's own context, so it
     *  needs a new task. */
    fun send(context: Context, link: String, title: String = "Share transition") {
        show(context, Intent(Intent.ACTION_SEND).setType("text/plain").putExtra(Intent.EXTRA_TEXT, link), title)
    }

    /** [picture] is a PNG in the cache's share folder. */
    fun sendPicture(context: Context, picture: File, title: String) {
        val uri = FileProvider.getUriForFile(context, "app.tonearm.share", picture)
        val send = Intent(Intent.ACTION_SEND).setType("image/png").putExtra(Intent.EXTRA_STREAM, uri)
            .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
        // Its preview in the share sheet.
        send.clipData = ClipData.newRawUri(null, uri)
        show(context, send, title)
    }

    private fun show(context: Context, send: Intent, title: String) {
        context.startActivity(Intent.createChooser(send, title).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
    }
}
