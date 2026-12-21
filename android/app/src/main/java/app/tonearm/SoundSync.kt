package app.tonearm

import android.content.Context
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.runtime.Composable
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
import kotlin.math.abs
import uniffi.tonearm_android.SoundOutput
import uniffi.tonearm_android.agoText
import uniffi.tonearm_android.setSoundSync
import uniffi.tonearm_android.soundOutputs
import uniffi.tonearm_android.soundSyncSteps
import uniffi.tonearm_android.useSoundOutput

/**
 * Sound sync: each output's own extra delay, for what a car or speaker holds
 * back without telling the phone. Set on its Settings page for every output
 * played through, or from Now Playing's menu for the one playing, where the
 * lyrics move as it changes. [CarLag] adds it.
 */
object SoundSync {
    /** The sheet from Now Playing's menu, shown by App over everything. */
    var open by mutableStateOf(false)

    /** Tells the core which output plays now, so its delay is the one used. */
    fun follow(context: Context) = useSoundOutput(currentOutput(context).soundName())
}

/** An output's name as Sound sync keeps it: the phone's speaker has none. */
fun OutputDevice?.soundName(): String = this?.name ?: "Phone speaker"

/** An output's name, when it was last played through or what is measured
 *  of it now, and its extra delay on a slider with Reset. */
@Composable
private fun SoundSyncControls(output: SoundOutput, playing: Boolean, modifier: Modifier = Modifier) {
    val steps = remember { soundSyncSteps() }
    val labels = remember(steps) { steps.map { "${if (it > 0) "+" else if (it < 0) "−" else ""}${abs(it)} ms" } }
    var extra by remember(output) { mutableIntStateOf(output.extraMs) }
    val set = { ms: Int ->
        extra = ms
        setSoundSync(output.name, ms)
    }
    Column(modifier, verticalArrangement = Arrangement.spacedBy(12.dp)) {
        SettingRow(
            output.name,
            if (playing) "Playing now • ${CarLag.measuredMs()} ms measured" else "Last used ${agoText(output.usedMillis)}",
        ) {
            PillButton("Reset", small = true, enabled = extra != 0) { set(0) }
        }
        StepSlider(labels, steps.indexOf(extra).coerceAtLeast(0)) { set(steps[it]) }
    }
}

/** Sound sync for the output playing now, from Now Playing's menu. */
@Composable
fun SoundSyncSheet() {
    val name = rememberOutputDevice().soundName()
    val output = remember(name) { soundOutputs().firstOrNull { it.name == name } }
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
                Title("Sound sync", size = 20.sp, weight = FontWeight.Bold)
                Dim("Move the slider until the lyrics land with what you hear.", 13.sp, lines = 2, modifier = Modifier.padding(top = 2.dp))
            }
            output?.let { SoundSyncControls(it, playing = true) }
        }
    }
}

/** Every output played through, the one playing first, each with its own
 *  extra delay. */
@Composable
internal fun SoundSyncPage() {
    val playing = rememberOutputDevice().soundName()
    val outputs = remember(playing) { soundOutputs() }
    Card {
        Column(Modifier.padding(20.dp), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Title("Lyrics and visuals in step", size = 16.sp)
            Dim(
                "Tonearm measures how late the phone's sound is heard, but a car or speaker can hold it back longer without saying. If the lyrics, haptics or the cover's pulse come early on one, move its slider later.",
                14.sp,
                lines = 6,
            )
        }
    }
    outputs.forEach { output ->
        Card { SoundSyncControls(output, output.name == playing, Modifier.padding(20.dp)) }
    }
}
