package app.tonearm

import java.util.concurrent.ConcurrentHashMap

/**
 * How far behind the phone the sound is heard while Android Auto plays it.
 * The phone's position is where the song is being decoded. The car's
 * speakers sound it a little later (the projection link and the car's own
 * buffer), so the lyrics on the phone run that much early unless they wait.
 */
object CarLag {
    /** Android Auto's own packages, which connect to the session while the car is in use. */
    private val projection = setOf(
        "com.google.android.projection.gearhead",
        "com.google.android.projection.gearhead.pwa",
    )
    private val connected = ConcurrentHashMap.newKeySet<Int>()

    /** What Android Auto adds, in milliseconds. */
    private const val LAG_MS = 350L

    fun connected(uid: Int, packageName: String) {
        if (packageName in projection) connected.add(uid)
    }

    fun disconnected(uid: Int) {
        connected.remove(uid)
    }

    /** Whether the music plays on another device: a Cast device, the
     *  computer this phone is a Tonearm Connect remote for, or a Party's
     *  host heard on the host's phone alone. The car and the phone then play
     *  none of it, so their delays don't apply (the core already takes a
     *  Cast device's own off the time). */
    @Volatile
    var elsewhere = false

    /** The delay to take off the song's time for the lyrics: the car's, else
     *  the phone's own output's, 0 while the music plays elsewhere. */
    fun ms(): Long = when {
        elsewhere -> 0
        connected.isNotEmpty() -> LAG_MS
        // The phone's own output: its buffers, and Bluetooth's delay.
        else -> OutputLatency.heardMs
    }
}
