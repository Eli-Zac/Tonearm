package app.tonearm

/** Every page kept in memory: signed in or out, they are another account's.
 *  On the main thread. */
fun forgetPages() {
    PageCache.clear()
    forgetLibrary()
}

/**
 * Swiping Tonearm off the recent apps closes it as far as you can see:
 * the music, Tonearm Connect, friends' alerts and Discord carry on in the
 * playback service, but the pages kept in memory go, so opening it again
 * starts from a fresh Home that loads as it does on a cold start, not
 * the old one scrolled where it was left.
 */
object Reopen {
    /** From the service's `onTaskRemoved`, on the main thread. */
    fun taskRemoved() {
        forgetPages()
        QuickAccess.shown = emptyList()
    }
}
