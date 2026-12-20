package app.tonearm

import android.content.Context
import android.content.Intent

/** Sharing a transition as a link (docs/transition-share.md): Android's
 *  share sheet with the link the core made. */
object TransitionShare {
    /** The link's share sheet. Started from the app's own context, so it
     *  needs a new task. */
    fun send(context: Context, link: String, title: String = "Share transition") {
        val send = Intent(Intent.ACTION_SEND).setType("text/plain").putExtra(Intent.EXTRA_TEXT, link)
        context.startActivity(Intent.createChooser(send, title).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
    }
}
