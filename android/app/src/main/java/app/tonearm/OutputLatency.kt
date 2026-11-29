package app.tonearm

import android.content.Context
import android.media.AudioAttributes
import android.media.AudioDeviceInfo
import android.media.AudioFormat
import android.media.AudioTimestamp
import android.media.AudioTrack
import android.util.Log
import java.util.concurrent.atomic.AtomicBoolean
import kotlin.concurrent.thread
import kotlin.math.roundToInt
import uniffi.tonearm_android.Tonearm

/**
 * How much longer the current output takes to be heard than the phone's own
 * speaker: Bluetooth earbuds and speakers add 100 to 300 ms that the engine
 * can't see. A Party guest listening on this phone plays that much ahead,
 * so it is heard in step with the host. (The speaker itself is the
 * baseline: on it a guest already sounds in step.)
 *
 * Measured with a short silent track: Android's playback timestamp says when
 * a frame reaches the output, Bluetooth's delay included, so the frames
 * written but not yet heard, less the track's own buffer, are the delay
 * past the mixer.
 */
object OutputLatency {
    private const val TAG = "Tonearm"
    private const val RATE = 48000
    private val running = AtomicBoolean(false)

    /** The speaker's own delay past the mixer, last time it was measured. */
    private const val PREFS = "output-latency"
    private const val SPEAKER_KEY = "speaker-ms"
    private const val SPEAKER_DEFAULT = 30

    /**
     * How long after the engine's place its sound is heard, in ms: the delay
     * past the mixer plus the engine's own buffer. What the lyrics take off
     * the time so the line lights as it is sung. Before the first
     * measurement, the speaker's (an S22 Ultra's engine track showed 189 ms
     * in `dumpsys media.audio_flinger`).
     */
    @Volatile
    var heardMs: Long = 190
        private set

    /**
     * The engine's own buffer, in ms. cpal's Oboe stream leaves the size to
     * Android, which gives a media track its smallest buffer: on the S22
     * Ultra 4430 frames at 44.1 kHz in float, 100 ms.
     */
    private fun engineBufferMs(): Int {
        val rate = 44100
        val bytes = AudioTrack.getMinBufferSize(rate, AudioFormat.CHANNEL_OUT_STEREO, AudioFormat.ENCODING_PCM_FLOAT)
        if (bytes <= 0) return 100
        return (bytes / 8 * 1000 / rate).coerceIn(10, 300)
    }

    /** Measures on a thread of its own and tells the core. Once at a time. */
    fun measure(context: Context, core: Tonearm) {
        if (!running.compareAndSet(false, true)) return
        thread(name = "output-latency", isDaemon = true) {
            try {
                val (device, ms) = probe() ?: return@thread
                val prefs = context.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
                val builtIn = device == AudioDeviceInfo.TYPE_BUILTIN_SPEAKER ||
                    device == AudioDeviceInfo.TYPE_BUILTIN_EARPIECE
                if (builtIn) prefs.edit().putInt(SPEAKER_KEY, ms).apply()
                val extra = if (builtIn) 0 else (ms - prefs.getInt(SPEAKER_KEY, SPEAKER_DEFAULT)).coerceAtLeast(0)
                val engine = engineBufferMs()
                heardMs = (ms + engine).toLong()
                Log.i(
                    TAG,
                    "output latency: device type $device, $ms ms past the mixer, $extra ms more than the speaker, " +
                        "engine buffer $engine ms, heard $heardMs ms after the engine's place",
                )
                core.partyOutputLatency(extra.toUInt())
            } catch (e: Throwable) {
                Log.w(TAG, "output latency: ${e.message}")
            } finally {
                running.set(false)
            }
        }
    }

    /** The output's type and its delay past the mixer in ms, or null if it couldn't be told. */
    private fun probe(): Pair<Int, Int>? {
        val format = AudioFormat.Builder()
            .setSampleRate(RATE)
            .setEncoding(AudioFormat.ENCODING_PCM_16BIT)
            .setChannelMask(AudioFormat.CHANNEL_OUT_STEREO)
            .build()
        val minBytes = AudioTrack.getMinBufferSize(RATE, AudioFormat.CHANNEL_OUT_STEREO, AudioFormat.ENCODING_PCM_16BIT)
        val track = AudioTrack.Builder()
            .setAudioAttributes(
                AudioAttributes.Builder()
                    .setUsage(AudioAttributes.USAGE_MEDIA)
                    .setContentType(AudioAttributes.CONTENT_TYPE_MUSIC)
                    .build(),
            )
            .setAudioFormat(format)
            .setBufferSizeInBytes(minBytes)
            .setTransferMode(AudioTrack.MODE_STREAM)
            .build()
        try {
            // 20 ms of silence at a time; writes wait while the track is full.
            val chunk = ShortArray(RATE / 50 * 2)
            var written = 0L
            val stamp = AudioTimestamp()
            val readings = ArrayList<Double>()
            track.play()
            val start = System.nanoTime()
            while (System.nanoTime() - start < 1_500_000_000L) {
                val n = track.write(chunk, 0, chunk.size)
                if (n > 0) written += n / 2
                // The first half second is the output waking up.
                if (System.nanoTime() - start < 500_000_000L) continue
                if (track.getTimestamp(stamp) && stamp.framePosition > 0) {
                    val heard = stamp.framePosition + (System.nanoTime() - stamp.nanoTime) * RATE / 1_000_000_000L
                    val waitingMs = (written - heard) * 1000.0 / RATE
                    val ownMs = track.bufferSizeInFrames * 1000.0 / RATE
                    readings += waitingMs - ownMs
                }
            }
            val device = track.routedDevice?.type ?: return null
            if (readings.size < 5) return null
            readings.sort()
            return device to readings[readings.size / 2].roundToInt().coerceAtLeast(0)
        } finally {
            runCatching { track.stop() }
            track.release()
        }
    }
}
