package app.tonearm

import android.view.MotionEvent
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.layout.boundsInWindow
import androidx.compose.ui.layout.onGloballyPositioned

/** Closes what is open when a finger lands off it. That touch does nothing
 *  else, so a tap to close never lands on what is under it. */
object TapOff {
    private class Open(var bounds: Rect = Rect.Zero, var close: () -> Unit = {})

    private var open: Open? = null
    private var closing = false

    /** Whether a touch on the app goes no further. */
    fun takes(event: MotionEvent): Boolean {
        if (event.actionMasked == MotionEvent.ACTION_DOWN) {
            val off = open?.takeUnless { it.bounds.contains(Offset(event.x, event.y)) }
            closing = off != null
            off?.close?.invoke()
        }
        return closing
    }

    @Composable
    fun closes(whileOpen: Boolean, close: () -> Unit): Modifier {
        val mine = remember { Open() }
        val current by rememberUpdatedState(close)
        DisposableEffect(whileOpen) {
            mine.close = { current() }
            if (whileOpen) open = mine
            onDispose { if (open === mine) open = null }
        }
        return Modifier.onGloballyPositioned { mine.bounds = it.boundsInWindow() }
    }
}
