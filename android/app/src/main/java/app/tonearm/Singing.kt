package app.tonearm

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlin.math.roundToInt
import kotlinx.coroutines.delay
import uniffi.tonearm_android.setSingingLevel
import uniffi.tonearm_android.singingAbout
import uniffi.tonearm_android.singingAvailable
import uniffi.tonearm_android.singingLevel

/** How loud the singing is, as in the desktop's Lyrics. */
object Singing {
    var open by mutableStateOf(false)

    val available get() = singingAvailable()
}

private const val STEPS = 10

/** Turns the singing down on every song, from Now Playing's menu. */
@Composable
fun SingingSheet(playing: String?) {
    var step by remember { mutableIntStateOf((singingLevel() * STEPS).roundToInt()) }
    var about by remember { mutableStateOf(singingAbout(playing)) }
    // The core says when this song can't, and turns it back up where the
    // phone can't keep up.
    LaunchedEffect(playing) {
        while (true) {
            about = singingAbout(playing)
            step = (singingLevel() * STEPS).roundToInt()
            delay(500)
        }
    }
    val labels = remember { (0..STEPS).map { "${it * 100 / STEPS}%" } }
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
                Title("Singing", size = 20.sp, weight = FontWeight.Bold)
                Dim(about, 13.sp, lines = 2, modifier = Modifier.padding(top = 2.dp))
            }
            StepSlider(labels, step) {
                setSingingLevel(it / STEPS.toFloat())
                step = (singingLevel() * STEPS).roundToInt()
            }
        }
    }
}
