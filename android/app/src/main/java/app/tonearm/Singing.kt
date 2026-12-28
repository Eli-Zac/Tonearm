package app.tonearm

import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.core.tween
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.media3.session.MediaController
import kotlinx.coroutines.delay
import uniffi.tonearm_android.setSingingLevel
import uniffi.tonearm_android.singingShown
import uniffi.tonearm_android.toggleSinging

/** How loud the singing is, on every song, and what the core says of it for
 *  the one playing, here or on the device this phone is a remote for. */
class Singing {
    /** Whether the device playing can turn the singing down. */
    var available by mutableStateOf(false)
        private set
    var level by mutableFloatStateOf(1f)
        private set
    var trouble by mutableStateOf("")
        private set
    var badge by mutableStateOf("")
        private set

    private var song: String? = null

    fun turn(to: Float) {
        setSingingLevel(to)
        read(song)
    }

    /** Off, or back to where it was. */
    fun toggle() {
        toggleSinging()
        read(song)
    }

    fun read(song: String?) {
        this.song = song
        val shown = singingShown(song)
        available = shown != null
        trouble = shown?.trouble.orEmpty()
        badge = shown?.badge.orEmpty()
        level = shown?.level ?: 1f
    }

    companion object {
        /** The sheet from the lyrics' corner, shown by App over everything. */
        var open by mutableStateOf(false)

        /** Shares the line being sung. Null with no lyrics to share. */
        var share by mutableStateOf<(() -> Unit)?>(null)
    }
}

/** The core says when a song can't have its singing turned down, and turns
 *  it back up where the phone can't keep up. */
@Composable
fun rememberSinging(controller: MediaController): Singing {
    val singing = remember { Singing().apply { read(controller.currentMediaItem?.mediaId) } }
    LaunchedEffect(singing) {
        while (true) {
            singing.read(controller.currentMediaItem?.mediaId)
            delay(500)
        }
    }
    return singing
}

/** The lyrics' own button, in their corner: a tap opens [SingingSheet], and
 *  holding it turns the singing off, or back on. */
@Composable
fun SingingButton(singing: Singing, onShare: (() -> Unit)?, modifier: Modifier = Modifier) {
    val show = {
        Singing.share = onShare
        Singing.open = true
    }
    Box(
        modifier.size(48.dp).clip(Tonearm.iconShape)
            .combinedClickable(
                onLongClickLabel = if (singing.level > 0f) "Turn the vocals off" else "Turn the vocals back on",
                onLongClick = {
                    singing.toggle()
                    if (singing.trouble.isNotEmpty()) show()
                },
                onClick = show,
            )
            .semantics { contentDescription = "Vocals" },
        contentAlignment = Alignment.Center,
    ) {
        val tone = if (singing.level < 1f) IconTone.On else IconTone.Idle
        Icon(Icons.lyrics, Modifier.offset(1.dp, 1.dp), role = IconRole.Secondary, tone = tone)
        ArtGlyph(Icons.sparkle, 28.dp, Modifier.offset((-7).dp, (-7).dp), tone, filled = singing.badge.isNotEmpty())
    }
}

/** How loud the singing is, and sharing the lyrics. */
@Composable
fun SingingSheet(controller: MediaController) {
    val singing = rememberSinging(controller)
    // Playback moved to a device that can't.
    if (!singing.available) LaunchedEffect(Unit) { Singing.open = false }
    // Kept for the badge to fade out by.
    var badge by remember { mutableStateOf("") }
    if (singing.badge.isNotEmpty()) badge = singing.badge
    SheetFrame(bottom = 12.dp) {
        SheetScroll {
            Column(Modifier.padding(horizontal = 20.dp, vertical = 14.dp)) {
                Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                    Title("Vocals", size = 20.sp, weight = FontWeight.Bold, modifier = Modifier.weight(1f))
                    AnimatedVisibility(singing.badge.isNotEmpty(), enter = fadeIn(tween(300)), exit = fadeOut(tween(300))) {
                        LiveTag(badge, Tonearm.text)
                    }
                }
                if (singing.trouble.isNotEmpty()) Dim(singing.trouble, 13.sp, lines = 3, modifier = Modifier.padding(top = 2.dp))
                SeekTrack(
                    singing.level,
                    Modifier.padding(top = 12.dp).semantics { contentDescription = "Vocals" },
                    onDrag = { at -> at?.let(singing::turn) },
                    onSeek = singing::turn,
                )
            }
            Singing.share?.let { share ->
                MenuEntry(Icons.share, "Share lyrics") {
                    Singing.open = false
                    share()
                }
            }
        }
    }
}
