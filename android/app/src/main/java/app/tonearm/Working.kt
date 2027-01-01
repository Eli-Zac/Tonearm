package app.tonearm

import androidx.compose.runtime.mutableStateMapOf
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

/**
 * What is on its way, each thing by a name of its own, as
 * "friends-invite/<account>": the button for it shows a spinner from the press
 * until it is done ([PillButton]'s `busy`). As the desktop's `Working`.
 */
object Working {
    /** How long a spinner shows at least: one gone sooner is only a flicker. */
    private const val LEAST_MS = 400L
    private val names = mutableStateMapOf<String, Unit>()
    /** Outlives the screen it was pressed on, so nothing stops half way. */
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)

    fun on(name: String): Boolean = name in names

    /** Runs [work] on the main thread as [name]. A second press while it is
     *  on its way does nothing. */
    fun start(name: String, work: suspend () -> Unit) {
        if (name in names) return
        names[name] = Unit
        scope.launch {
            val since = System.nanoTime()
            try {
                work()
            } finally {
                withContext(NonCancellable) { delay(LEAST_MS - (System.nanoTime() - since) / 1_000_000) }
                names.remove(name)
            }
        }
    }
}
