package app.tonearm

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.withContext
import uniffi.tonearm_android.DjGenre
import uniffi.tonearm_android.Tonearm as Core

/** The browse id of Tonearm DJ's card (`live::ID`). */
const val DJ_LIVE = "tonearm:dj:live"

/** Tonearm DJ's picker, opened from its card and shown by App over
 *  everything, as the sleep timer is. */
object LiveDj {
    var open by mutableStateOf(false)
}

/**
 * Tonearm DJ's picker (docs/tonearm-dj.md): genres to keep to, or none, and
 * how much of it is new music. Signed out of Tonearm, it says it needs an
 * account instead.
 */
@Composable
fun LiveDjSheet(core: Core, onCancel: () -> Unit, onSignIn: () -> Unit, onStart: (genres: List<String>, level: Int) -> Unit) {
    val choices = remember { core.djChoices() }
    Column(
        Modifier
            .fillMaxWidth()
            .clip(Tonearm.sheetShape)
            .background(Tonearm.raised)
            .navigationBarsPadding()
            .padding(top = 10.dp, bottom = 16.dp),
    ) {
        GrabBar(Modifier.align(Alignment.CenterHorizontally))
        Column(Modifier.padding(horizontal = 20.dp, vertical = 14.dp), verticalArrangement = Arrangement.spacedBy(14.dp)) {
            Column {
                Title("Tonearm DJ", size = 20.sp, weight = FontWeight.Bold)
                Dim(
                    if (choices.open) "Picks songs you'll like and mixes them as it goes. Choose genres to keep to, or none for anything you like."
                    else "Picks songs you'll like and mixes them as it goes. Sign in to your Tonearm account to use it.",
                    13.sp, lines = 3, modifier = Modifier.padding(top = 2.dp),
                )
            }
            if (choices.open) {
                var picked by remember { mutableStateOf(choices.genres.toSet()) }
                var level by remember { mutableIntStateOf(choices.level.toInt()) }
                val genres by produceState<List<DjGenre>?>(null) { value = withContext(Dispatchers.IO) { core.djGenres() } }
                Genres(core, genres, picked) { picked = if (it in picked) picked - it else picked + it }
                Column {
                    Title("New music", size = 15.sp, weight = FontWeight.Bold)
                    StepSlider(choices.levels, level) { level = it }
                }
                Buttons("Start", onCancel) {
                    // Only ones on show: a genre you no longer play can't be put out.
                    onStart(genres?.map { it.tag }?.filter { it in picked } ?: picked.toList(), level)
                }
            } else {
                Buttons("Sign in", onCancel, onSignIn)
            }
        }
    }
}

/** The genres, in room kept from the start, so nothing under them moves when
 *  they come. The first time they take a while: it says so, and how far it
 *  has got. */
@Composable
private fun Genres(core: Core, genres: List<DjGenre>?, picked: Set<String>, onPick: (String) -> Unit) {
    val wait = remember { core.djGettingReady() }
    Column(
        Modifier.fillMaxWidth().height(160.dp).verticalScroll(rememberScrollState()),
        verticalArrangement = Arrangement.spacedBy(14.dp),
    ) {
        FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            if (genres == null) {
                List(if (wait == null) 12 else 8) { i -> 62 + 18 * (i * 2 % 4) }
                    .forEach { w -> Bone(Modifier.width(w.dp).height(34.dp), Tonearm.iconShape) }
            } else {
                genres.forEach { g -> Chip(g.name, selected = g.tag in picked) { onPick(g.tag) } }
            }
        }
        if (genres?.isEmpty() == true) Dim(core.djNoGenres(), lines = 3)
        if (genres == null && wait != null) {
            val gathered by produceState(-1f) {
                while (true) {
                    value = core.djGathering()
                    delay(250)
                }
            }
            Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                Dim(wait, lines = 3)
                ProgressBar(gathered, glideMs = 1200)
            }
        }
    }
}

@Composable
private fun Buttons(go: String, onCancel: () -> Unit, onGo: () -> Unit) {
    Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(10.dp, Alignment.End)) {
        PillButton("Cancel", onClick = onCancel)
        PillButton(go, primary = true, onClick = onGo)
    }
}
