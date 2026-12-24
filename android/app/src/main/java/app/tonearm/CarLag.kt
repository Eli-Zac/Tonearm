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

    /** Before the output stream has measured its delay: an S22 Ultra's
     *  speaker's (189 ms in `dumpsys media.audio_flinger`). */
    private const val UNMEASURED_MS = 190L

    /** How late the output's sound is heard as the phone can tell: the
     *  car's, else the phone's own output's as its stream measures it
     *  (Android's buffers, and Bluetooth's delay). */
    fun measuredMs(): Long =
        if (connected.isNotEmpty()) LAG_MS
        else uniffi.tonearm_android.heardDelayMs().toLong().takeIf { it > 0 } ?: UNMEASURED_MS

    /** The delay to take off the song's time for the lyrics, haptics and the
     *  cover's pulse: what is measured and the output's [SoundSync] delay, 0
     *  while the music plays elsewhere. */
    fun ms(): Long =
        if (elsewhere) 0 else (measuredMs() + uniffi.tonearm_android.soundSyncMs()).coerceAtLeast(0)
}
