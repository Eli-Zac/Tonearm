package app.tonearm

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import uniffi.tonearm_android.SleepLine
import uniffi.tonearm_android.SleepTimer

/**
 * The sleep timer's choices, as the desktop's menu: more time and Turn off
 * while one runs, the lengths, and the end of the song or the queue, the
 * running one in the accent with the time left above.
 */
@Composable
fun SleepSheet(timer: SleepTimer?, onPick: (SleepLine) -> Unit) {
    val lines = timer?.lines.orEmpty()
    ChoiceSheet("Sleep timer", timer?.text.orEmpty(), lines.map { it.name }, lines.indexOfFirst { it.choice == timer?.choice }) {
        lines.getOrNull(it)?.let(onPick)
    }
}

/** Asks how long the sleep timer runs, for its Custom length, in minutes. */
@Composable
fun SleepLengthSheet(onCancel: () -> Unit, onStart: (Int) -> Unit) {
    // Past the longest of the lengths offered beside it.
    var hours by remember { mutableIntStateOf(1) }
    var minutes by remember { mutableIntStateOf(30) }
    val length = hours * 60 + minutes
    SheetFrame {
        Column(Modifier.padding(horizontal = 20.dp, vertical = 14.dp), verticalArrangement = Arrangement.spacedBy(14.dp)) {
            Title("Custom length", size = 20.sp, weight = FontWeight.Bold)
            Row(Modifier.fillMaxWidth(), Arrangement.Center, Alignment.Bottom) {
                NumberWheel("Hours", 12, hours, { hours = it }, Modifier.width(112.dp))
                Box(Modifier.height(WheelHeight), contentAlignment = Alignment.Center) { Title(":", size = 44.sp, weight = FontWeight.SemiBold) }
                NumberWheel("Minutes", 60, minutes, { minutes = it }, Modifier.width(112.dp))
            }
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(10.dp, Alignment.End)) {
                PillButton("Cancel", onClick = onCancel)
                PillButton("Start", primary = true, enabled = length > 0) { onStart(length) }
            }
        }
    }
}

/** A list in a sheet, asked for from anywhere (Library's Sort by)
 *  and shown by App over everything, as the sleep timer is. */
class ChoiceRequest(
    val title: String,
    val options: List<String>,
    /** The one in use, or -1; null for a list of things to do, not to pick from. */
    val picked: Int?,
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
 *  Sort by. With [picked] null it is a menu, with a menu's rows: an artist's
 *  links. */
@Composable
fun ChoiceSheet(title: String, line: String, options: List<String>, picked: Int?, marks: Map<Int, String> = emptyMap(), onPick: (Int) -> Unit) {
    val running = picked
    SheetFrame(bottom = 12.dp) {
        Column(Modifier.padding(horizontal = if (picked == null) MENU_EDGE else 20.dp, vertical = 14.dp)) {
            Title(title, size = 20.sp, weight = FontWeight.Bold)
            if (line.isNotEmpty()) Dim(line, 13.sp, modifier = Modifier.padding(top = 2.dp))
        }
        SheetScroll {
            options.forEachIndexed { i, option ->
                if (picked == null) {
                    MenuEntry(option, { onPick(i) }, icon = marks[i]?.let { mark -> { Icon(mark, role = IconRole.Control, tone = IconTone.Idle) } })
                    return@forEachIndexed
                }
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
}
