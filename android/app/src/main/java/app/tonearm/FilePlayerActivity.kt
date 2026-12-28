package app.tonearm

import android.graphics.BitmapFactory
import android.net.Uri
import android.os.Bundle
import android.provider.OpenableColumns
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.tween
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Text
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.Composable
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.media3.common.AudioAttributes
import androidx.media3.common.C
import androidx.media3.common.MediaItem
import androidx.media3.common.MediaMetadata
import androidx.media3.common.Player
import androidx.media3.exoplayer.ExoPlayer
import kotlinx.coroutines.delay

/**
 * An audio file opened with Tonearm (from Files, a chat, a download), played
 * in a small popup over whatever was on screen, as YouTube Music does: on
 * this phone, with a player of its own, never in Tonearm's queue or on a
 * Tonearm Connect device. Playing it takes the phone's audio, so Tonearm's
 * own music here pauses; a Connect device carries on. Closing it stops it.
 */
class FilePlayerActivity : ComponentActivity() {
    private var player: ExoPlayer? = null
    private var fileName by mutableStateOf("")

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        val uri = intent?.data
        if (uri == null) {
            finish()
            return
        }
        val exo = ExoPlayer.Builder(this)
            .setAudioAttributes(
                AudioAttributes.Builder().setUsage(C.USAGE_MEDIA).setContentType(C.AUDIO_CONTENT_TYPE_MUSIC).build(),
                /* handleAudioFocus = */ true,
            )
            .setHandleAudioBecomingNoisy(true)
            .build()
        player = exo
        exo.setMediaItem(MediaItem.fromUri(uri))
        exo.prepare()
        exo.play()
        fileName = nameOf(uri)
        setContent {
            TonearmTheme {
                FilePopup(exo, fileName) { finish() }
            }
        }
    }

    /** Opened with another file while showing: that one plays instead. */
    override fun onNewIntent(intent: android.content.Intent) {
        super.onNewIntent(intent)
        val uri = intent.data ?: return
        setIntent(intent)
        fileName = nameOf(uri)
        player?.run {
            setMediaItem(MediaItem.fromUri(uri))
            prepare()
            play()
        }
    }

    /** Left for another app, it has no controls anywhere, so it pauses. The
     *  screen going off leaves it playing. */
    override fun onStop() {
        super.onStop()
        if (getSystemService(android.os.PowerManager::class.java).isInteractive) player?.pause()
    }

    override fun onDestroy() {
        player?.release()
        player = null
        super.onDestroy()
    }

    private fun nameOf(uri: Uri): String =
        (if (uri.scheme == "file") uri.lastPathSegment else runCatching {
            contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use { c ->
                if (c.moveToFirst()) c.getString(0) else null
            }
        }.getOrNull())?.substringBeforeLast('.') ?: "Audio"
}

/** The popup: the file's cover, its title and artist from its tags (else
 *  its name), a seek bar and play/pause, on a card at the bottom. A tap
 *  above the card closes it. */
@Composable
private fun FilePopup(player: ExoPlayer, fileName: String, onClose: () -> Unit) {
    var meta by remember { mutableStateOf(player.mediaMetadata) }
    var playing by remember { mutableStateOf(player.playWhenReady) }
    var failed by remember { mutableStateOf(false) }
    // The listener below stays as another file opens.
    LaunchedEffect(fileName) { if (player.playerError == null) failed = false }
    var position by remember { mutableLongStateOf(0L) }
    var duration by remember { mutableLongStateOf(0L) }
    // While dragging, the bar follows the finger rather than the player.
    var dragging by remember { mutableStateOf<Float?>(null) }
    LaunchedEffect(player) {
        val listener = object : Player.Listener {
            override fun onMediaMetadataChanged(m: MediaMetadata) { meta = m }
            override fun onPlayerError(error: androidx.media3.common.PlaybackException) {
                failed = true
                player.pause()
            }
            override fun onPlayWhenReadyChanged(play: Boolean, reason: Int) { playing = play }
            override fun onPlaybackStateChanged(state: Int) {
                // Played to the end: back to the start, paused, as YouTube Music's.
                if (state == Player.STATE_ENDED) {
                    player.pause()
                    player.seekTo(0)
                }
            }
        }
        player.addListener(listener)
        // A file that can't be read fails before the listener is there.
        player.playerError?.let { listener.onPlayerError(it) }
        playing = player.playWhenReady
        try {
            while (true) {
                position = player.currentPosition.coerceAtLeast(0)
                duration = player.duration.takeIf { it > 0 } ?: 0
                delay(200)
            }
        } finally {
            player.removeListener(listener)
        }
    }
    val art = remember(meta.artworkData) {
        meta.artworkData?.let { runCatching { BitmapFactory.decodeByteArray(it, 0, it.size)?.asImageBitmap() }.getOrNull() }
    }
    // The card rises in, as a sheet does.
    val rise = remember { Animatable(1f) }
    LaunchedEffect(Unit) { rise.animateTo(0f, tween(260)) }

    val none = remember { MutableInteractionSource() }
    Box(
        Modifier.fillMaxSize().background(Color(0x99000000))
            .clickable(interactionSource = none, indication = null, onClick = onClose),
    ) {
        Column(
            Modifier.align(Alignment.BottomCenter)
                .navigationBarsPadding()
                .padding(12.dp)
                .graphicsLayer { translationY = rise.value * 400f; alpha = 1f - rise.value }
                .fillMaxWidth()
                .clip(Tonearm.panelShape)
                .background(Tonearm.raised)
                // Taps on the card stay on it.
                .clickable(interactionSource = remember { MutableInteractionSource() }, indication = null) {}
                .padding(16.dp),
        ) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Box(
                    Modifier.size(64.dp).clip(Tonearm.artShape(64.dp)).background(Tonearm.island),
                    contentAlignment = Alignment.Center,
                ) {
                    if (art != null) {
                        Image(art, null, Modifier.fillMaxSize(), contentScale = ContentScale.Crop)
                    } else {
                        ArtGlyph(Icons.nowPlaying, box = 64.dp, tone = IconTone.Idle)
                    }
                }
                Spacer(Modifier.width(14.dp))
                Column(Modifier.weight(1f)) {
                    Text(
                        meta.title?.toString()?.ifBlank { null } ?: fileName,
                        color = Tonearm.text, fontSize = 17.sp, fontWeight = FontWeight.Bold,
                        maxLines = 1, overflow = TextOverflow.Ellipsis,
                    )
                    val artist = if (failed) "This file can't be played" else (meta.artist ?: meta.albumArtist)?.toString().orEmpty()
                    if (artist.isNotBlank()) {
                        Text(artist, color = Tonearm.dim, fontSize = 14.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
                    }
                }
                Spacer(Modifier.width(8.dp))
                RoundButton(if (playing) Icons.pause else Icons.play, accent = true, size = 48.dp) {
                    if (player.playWhenReady) player.pause() else player.play()
                }
            }
            val fraction = if (duration > 0) position.toFloat() / duration else 0f
            SeekTrack(
                dragging ?: fraction,
                Modifier.padding(top = 8.dp),
                onDrag = { dragging = it },
                onSeek = { if (duration > 0) player.seekTo((it * duration).toLong()) },
            )
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
                val shown = dragging?.let { (it * duration).toLong() } ?: position
                Text(fileClock(shown), color = Tonearm.dim, fontSize = 12.sp)
                Text(if (duration > 0) fileClock(duration) else "", color = Tonearm.dim, fontSize = 12.sp)
            }
        }
    }
}

private fun fileClock(ms: Long): String {
    val seconds = ms / 1000
    return "%d:%02d".format(seconds / 60, seconds % 60)
}
