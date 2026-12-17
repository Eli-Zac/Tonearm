package app.tonearm

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.*
import androidx.compose.material3.Text
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import uniffi.tonearm_android.LastMix
import uniffi.tonearm_android.ReportReason
import uniffi.tonearm_android.ReportSide

/** Report last mix, asked for from the playing song's menu and shown by
 *  App over everything, as the sleep timer is. */
object MixReport {
    var open by mutableStateOf<LastMix?>(null)
}

/**
 * Report last mix (docs/mix-reports.md): the two songs of the mix just
 * heard, with their covers and when it was, so it is never mistaken for
 * the one coming up; then what was off, any number of reasons or none,
 * and an Other line. Send is always on.
 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
fun MixReportSheet(mix: LastMix, reasons: List<ReportReason>, busy: Boolean, onCancel: () -> Unit, onSend: (List<String>, String) -> Unit) {
    var picked by remember(mix) { mutableStateOf(setOf<String>()) }
    var note by remember(mix) { mutableStateOf("") }
    Column(
        Modifier
            .fillMaxWidth()
            .clip(Tonearm.sheetShape)
            .background(Tonearm.raised)
            .navigationBarsPadding()
            .imePadding()
            .padding(top = 10.dp, bottom = 16.dp),
    ) {
        GrabBar(Modifier.align(Alignment.CenterHorizontally))
        Column(Modifier.padding(horizontal = 20.dp, vertical = 14.dp), verticalArrangement = Arrangement.spacedBy(14.dp)) {
            Column {
                Title("Report last mix", size = 20.sp, weight = FontWeight.Bold)
                Dim(mix.mixed, 13.sp, modifier = Modifier.padding(top = 2.dp))
            }
            Row(
                Modifier.fillMaxWidth().clip(Tonearm.rowShape).background(Color(0x0EFFFFFF)).padding(10.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                ReportEnd(mix.from, Modifier.weight(1f))
                Icon(Icons.right, role = IconRole.Small, tone = IconTone.Idle)
                ReportEnd(mix.to, Modifier.weight(1f))
            }
            Title("What was off?", size = 15.sp, weight = FontWeight.Bold)
            FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                reasons.forEach { r ->
                    Chip(r.label, selected = r.key in picked) {
                        picked = if (r.key in picked) picked - r.key else picked + r.key
                    }
                }
            }
            TextBox("Anything else?", "Anything else? (optional)", note) { note = it.take(200) }
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(10.dp, Alignment.End)) {
                PillButton("Cancel", onClick = onCancel)
                PillButton(if (busy) "Sending…" else "Send", primary = true) {
                    if (!busy) onSend(reasons.map { it.key }.filter { it in picked }, note)
                }
            }
        }
    }
}

@Composable
private fun ReportEnd(side: ReportSide, modifier: Modifier) {
    Row(modifier, verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        Art(side.cover.ifEmpty { null }, 40.dp)
        Column(Modifier.weight(1f)) {
            Title(side.title, size = 14.sp)
            Dim(side.artist, 12.sp)
        }
    }
}
