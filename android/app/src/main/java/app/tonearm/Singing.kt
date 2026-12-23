package app.tonearm

import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.core.tween
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.foundation.background
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.navigationBarsPadding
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
import uniffi.tonearm_android.singingAvailable
import uniffi.tonearm_android.singingBadge
import uniffi.tonearm_android.singingLevel
import uniffi.tonearm_android.singingTrouble
import uniffi.tonearm_android.toggleSinging

/** Whether the singing can be turned down: not on another device's song,
 *  whose sound isn't made here. */
@Composable
fun singingHere(): Boolean = remember { singingAvailable() } && !CarLag.elsewhere

/** How loud the singing is, on every song, and what the core says of it for
 *  the one playing. */
class Singing {
    var level by mutableFloatStateOf(singingLevel())
        private set
    var trouble by mutableStateOf("")
        private set
    var badge by mutableStateOf("")
        private set

    fun turn(to: Float) {
        setSingingLevel(to)
        level = singingLevel()
    }

    /** Off, or back to where it was. */
    fun toggle() {
        toggleSinging()
        level = singingLevel()
    }

    fun read(song: String?) {
        trouble = singingTrouble(song)
        badge = singingBadge(song)
        level = singingLevel()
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
private fun rememberSinging(controller: MediaController): Singing {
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
fun SingingButton(controller: MediaController, onShare: (() -> Unit)?, modifier: Modifier = Modifier) {
    val singing = rememberSinging(controller)
    val show = {
        Singing.share = onShare
        Singing.open = true
    }
    Box(
        modifier.size(48.dp).clip(Tonearm.iconShape)
            .combinedClickable(
                onLongClickLabel = if (singing.level > 0f) "Turn the singing off" else "Turn the singing back on",
                onLongClick = {
                    singing.toggle()
                    if (singing.trouble.isNotEmpty()) show()
                },
                onClick = show,
            )
            .semantics { contentDescription = "Singing volume" },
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
    // Kept for the badge to fade out by.
    var badge by remember { mutableStateOf("") }
    if (singing.badge.isNotEmpty()) badge = singing.badge
    Column(
        Modifier
            .fillMaxWidth()
            .clip(Tonearm.sheetShape)
            .background(Tonearm.raised)
            .navigationBarsPadding()
            .padding(top = 10.dp, bottom = 12.dp),
    ) {
        GrabBar(Modifier.align(Alignment.CenterHorizontally))
        Column(Modifier.padding(horizontal = 20.dp, vertical = 14.dp)) {
            Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                Title("Singing volume", size = 20.sp, weight = FontWeight.Bold, modifier = Modifier.weight(1f))
                AnimatedVisibility(singing.badge.isNotEmpty(), enter = fadeIn(tween(300)), exit = fadeOut(tween(300))) {
                    Tag(badge, Tonearm.text)
                }
            }
            Dim(singing.trouble.ifEmpty { "On every song, until you close Tonearm." }, 13.sp, modifier = Modifier.padding(top = 2.dp))
            SeekTrack(
                singing.level,
                Modifier.padding(top = 12.dp).semantics { contentDescription = "Singing volume" },
                onDrag = { at -> at?.let(singing::turn) },
                onSeek = singing::turn,
            )
        }
        Singing.share?.let { share ->
            MenuEntry(Icons.shareNetwork, "Share lyrics") {
                Singing.open = false
                share()
            }
        }
    }
}
