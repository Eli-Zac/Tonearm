package app.tonearm

import androidx.compose.runtime.getValue
import androidx.compose.runtime.setValue
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import uniffi.tonearm_android.SleepTimer

/**
 * The sleep timer's choices, as the desktop's menu: Off, the lengths and
 * the end of the song, the running one in the accent with the time left
 * above.
 */
@Composable
fun SleepSheet(options: List<String>, timer: SleepTimer?, onPick: (Int) -> Unit) {
    ChoiceSheet("Sleep timer", timer?.text.orEmpty(), options, timer?.choice?.toInt() ?: 0, onPick = onPick)
}

/** A pick-one list in a sheet, asked for from anywhere (Library's Sort by)
 *  and shown by App over everything, as the sleep timer is. */
class ChoiceRequest(
    val title: String,
    val options: List<String>,
    val picked: Int,
    /** An icon glyph for each option that has one, by place; the rest keep
     *  its room so every option's words start in line. */
    val marks: Map<Int, String> = emptyMap(),
    val onPick: (Int) -> Unit,
)

object Choices {
    var open by androidx.compose.runtime.mutableStateOf<ChoiceRequest?>(null)
}

/** A sheet of choices: a title (and a line under it), then the options,
 *  the one in use in the accent with a dot. The sleep timer's and Library's
 *  Sort by. */
@Composable
fun ChoiceSheet(title: String, line: String, options: List<String>, picked: Int, marks: Map<Int, String> = emptyMap(), onPick: (Int) -> Unit) {
    val running = picked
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
            Title(title, size = 20.sp, weight = FontWeight.Bold)
            if (line.isNotEmpty()) Dim(line, 13.sp, modifier = Modifier.padding(top = 2.dp))
        }
        options.forEachIndexed { i, option ->
            val on = i == running
            Row(
                Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 8.dp)
                    .clip(Tonearm.rowShape)
                    .clickable { onPick(i) }
                    .heightIn(min = 48.dp)
                    .padding(horizontal = 12.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                if (marks.isNotEmpty()) {
                    val mark = marks[i]
                    Box(Modifier.width(IconRole.Small.size + 10.dp)) {
                        if (mark != null) Icon(mark, role = IconRole.Small, tone = if (on) IconTone.On else IconTone.Idle)
                    }
                }
                Title(
                    option, size = 15.sp,
                    color = if (on) Tonearm.accent else Tonearm.text,
                    weight = if (on) FontWeight.SemiBold else FontWeight.Normal,
                    modifier = Modifier.weight(1f),
                )
                if (on) Box(Modifier.size(6.dp).clip(CircleShape).background(Tonearm.accent))
            }
        }
    }
}
