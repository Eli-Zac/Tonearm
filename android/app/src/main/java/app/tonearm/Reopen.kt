package app.tonearm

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
        PageCache.clear()
        forgetLibrary()
        QuickAccess.shown = emptyList()
    }
}
