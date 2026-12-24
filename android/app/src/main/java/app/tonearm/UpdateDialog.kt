package app.tonearm

import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.tween
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.Image
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.ui.Alignment
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.ColorFilter
import androidx.compose.ui.res.painterResource
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import uniffi.tonearm_android.Tonearm as Core

// The app's update, as it shows on Settings' version card and in the dialog
// that tells of a new version when the app opens.

/** Whether an update is under way: being looked for, downloaded or installed. */
internal val Updater.State.busy: Boolean
    get() = this is Updater.State.Checking || this is Updater.State.Downloading || this is Updater.State.Installing

/** What the update is doing, in a line. */
internal fun updateStatus(): String {
    val state = Updater.state
    val found = Updater.available
    return when {
        state is Updater.State.Failed -> state.message
        state is Updater.State.Checking -> "Checking for updates…"
        state is Updater.State.Downloading -> {
            val at = Updater.progress
            if (at >= 0f) "Downloading Tonearm $found… ${(at * 100).toInt()}%" else "Downloading Tonearm $found…"
        }
        state is Updater.State.Installing -> "Installing Tonearm $found…"
        found != null -> "Tonearm $found is available."
        Updater.upToDate -> "You have the latest version."
        else -> "Updates come from the GitHub releases page."
    }
}

/**
 * How far something has got: a thin bar filling from 0 to 1, or a band of
 * light running along it while `value` is below 0, not known yet. Not
 * `busy`, it is empty but keeps its room, so nothing moves as it comes and
 * goes.
 */
@Composable
internal fun ProgressBar(value: Float, modifier: Modifier = Modifier, busy: Boolean = true, glideMs: Int = 150) {
    val filled by animateFloatAsState(value.coerceIn(0f, 1f), tween(glideMs), label = "progress")
    Box(
        modifier.fillMaxWidth().height(4.dp).clip(Tonearm.barShape)
            .background(if (busy) Color(0x24FFFFFF) else Color.Transparent),
    ) {
        when {
            !busy -> {}
            value >= 0f -> Box(Modifier.fillMaxWidth(filled).fillMaxHeight().clip(Tonearm.barShape).background(Tonearm.accent))
            else -> LoadingSweep()
        }
    }
}

/** The update's, under its status line: filling as it downloads, running
 *  while it is looked for or installed. */
@Composable
internal fun UpdateBar(modifier: Modifier = Modifier) {
    val state = Updater.state
    ProgressBar(if (state is Updater.State.Downloading) Updater.progress else -1f, modifier, busy = state.busy)
}

/** A size in bytes as "44.3 MB". */
internal fun megabytes(bytes: Long): String = "%.1f MB".format(bytes / 1048576.0)

/** `2026-11-29` as "29 Nov 2026", or empty. */
private fun released(date: String): String =
    runCatching {
        java.time.LocalDate.parse(date).format(java.time.format.DateTimeFormatter.ofPattern("d MMM yyyy", java.util.Locale.ENGLISH))
    }.getOrDefault("")

/**
 * Tells of a new version when the app opens. A header in the logo's red
 * names it, with this version and when it came out under it;
 * then what's new, from its release notes; then Download now or Remind me
 * later. Once the download starts, its progress shows in place of the
 * buttons; hiding the dialog leaves it going, and Settings shows it.
 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
fun UpdateDialog(core: Core) {
    val version = Updater.available
    if (!Updater.prompt || version == null) return
    val context = LocalContext.current
    val current = remember { Updater.current(context) }
    val state = Updater.state
    val close = { Updater.prompt = false }
    Dialog(onDismissRequest = close, properties = DialogProperties(usePlatformDefaultWidth = false)) {
        Column(
            Modifier.padding(horizontal = 20.dp).fillMaxWidth().widthIn(max = 520.dp)
                .clip(Tonearm.panelShape).background(Tonearm.raised)
                .border(1.dp, Tonearm.line, Tonearm.panelShape),
        ) {
            UpdateHero(version)
            Column(Modifier.padding(start = 24.dp, end = 24.dp, top = 16.dp, bottom = 24.dp)) {
                // What it is beside what's here: this version, its size, its day.
                // They wrap to a second line when they don't fit, rather
                // than the last one being squeezed to its first character.
                FlowRow(
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                    verticalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    // The size is on the Download button.
                    MetaPill("You have $current")
                    released(Updater.date).takeIf { it.isNotEmpty() }?.let { MetaPill("Released $it") }
                }
                val notes = Updater.notes
                if (notes.isNotBlank()) {
                    Spacer(Modifier.height(20.dp))
                    Text(
                        "WHAT'S NEW", color = Tonearm.dim, fontFamily = Tonearm.font, fontWeight = FontWeight.Bold,
                        fontSize = 12.sp, letterSpacing = 1.2.sp,
                    )
                    Spacer(Modifier.height(10.dp))
                    FadingScroll(Modifier.fillMaxWidth().heightIn(max = 340.dp)) { ReleaseNotes(notes) }
                }
                Spacer(Modifier.height(20.dp))
                if (state.busy || state is Updater.State.Failed) {
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Dim(updateStatus(), 14.sp, lines = 3, modifier = Modifier.weight(1f))
                        // How much of it is here, as it comes.
                        val at = Updater.progress
                        if (state is Updater.State.Downloading && at >= 0f && Updater.size > 0) {
                            Dim("${megabytes((Updater.size * at).toLong())} of ${megabytes(Updater.size)}", 13.sp,
                                modifier = Modifier.padding(start = 8.dp))
                        }
                    }
                    Spacer(Modifier.height(10.dp))
                    UpdateBar()
                    Spacer(Modifier.height(18.dp))
                }
                if (state.busy) {
                    PillButton("Hide", modifier = Modifier.fillMaxWidth(), onClick = close)
                } else {
                    val size = if (Updater.size > 0) " • ${megabytes(Updater.size)}" else ""
                    PillButton(
                        if (state is Updater.State.Failed) "Try again" else "Download now$size",
                        primary = true,
                        modifier = Modifier.fillMaxWidth().height(44.dp),
                    ) { Updater.start(core, context) }
                    Spacer(Modifier.height(8.dp))
                    PillButton("Remind me later", modifier = Modifier.fillMaxWidth().height(44.dp), onClick = close)
                }
            }
        }
    }
}

/** The dialog's top: a glow in the logo's red, the logo on a glass tile,
 *  "New version" and the version's name. */
@Composable
private fun UpdateHero(version: String) {
    Box(
        Modifier.fillMaxWidth().height(156.dp)
            .background(Brush.linearGradient(listOf(Color(0xFFEC343A), Color(0xFF8E1B3A), Tonearm.raised),
                start = androidx.compose.ui.geometry.Offset(0f, 0f),
                end = androidx.compose.ui.geometry.Offset(900f, 700f))),
    ) {
        // A softer light from the top right corner.
        Box(
            Modifier.matchParentSize().background(
                Brush.radialGradient(
                    listOf(Color(0x40FFFFFF), Color.Transparent),
                    center = androidx.compose.ui.geometry.Offset(1000f, -80f), radius = 700f,
                ),
            ),
        )
        // The top of a record: its middle just below the header, so its
        // grooves arc up across it, faint, with a gap between tracks here
        // and there and a sheen where the light catches them.
        Canvas(Modifier.matchParentSize().clipToBounds()) {
            val center = androidx.compose.ui.geometry.Offset(size.width / 2f, size.height * 1.35f)
            val groove = 5.dp.toPx()
            val stroke = Stroke(width = 1.dp.toPx())
            val first = size.height * 0.55f
            val last = size.width * 0.95f
            var r = first
            var i = 0
            while (r < last) {
                // Every ninth groove a track gap: a touch brighter.
                val gap = i % 9 == 8
                drawCircle(Color.White.copy(alpha = if (gap) 0.13f else 0.05f), radius = r, center = center, style = stroke)
                r += if (gap) groove * 1.8f else groove
                i++
            }
            // The light catching the grooves, a soft band across the top.
            drawCircle(
                Brush.sweepGradient(
                    0f to Color.Transparent, 0.62f to Color.Transparent,
                    0.72f to Color.White.copy(alpha = 0.10f),
                    0.82f to Color.Transparent, 1f to Color.Transparent,
                    center = center,
                ),
                radius = (first + last) / 2f, center = center,
                style = Stroke(width = last - first),
            )
        }
        // Fades into the card below, so the header has no hard edge.
        Box(
            Modifier.align(Alignment.BottomCenter).fillMaxWidth().height(40.dp)
                .background(Brush.verticalGradient(listOf(Color.Transparent, Tonearm.raised))),
        )
        Row(
            Modifier.align(Alignment.BottomStart).padding(start = 24.dp, end = 24.dp, bottom = 14.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Box(
                Modifier.size(56.dp).clip(Tonearm.iconShape).background(Color(0x33FFFFFF))
                    .border(1.dp, Color(0x40FFFFFF), Tonearm.iconShape),
                contentAlignment = Alignment.Center,
            ) {
                Image(painterResource(R.drawable.logo_tonearm), null, Modifier.size(30.dp),
                    colorFilter = ColorFilter.tint(Color.White))
            }
            Column(Modifier.padding(start = 16.dp)) {
                Text(
                    "NEW VERSION", color = Color(0xD9FFFFFF), fontFamily = Tonearm.font, fontWeight = FontWeight.Bold,
                    fontSize = 12.sp, letterSpacing = 1.4.sp,
                )
                Title("Tonearm $version", size = 26.sp, weight = FontWeight.ExtraBold, color = Color.White)
            }
        }
    }
}

/** A small rounded tag of plain facts, as "44.3 MB". */
@Composable
private fun MetaPill(text: String) {
    Box(
        Modifier.clip(Tonearm.tagShape).background(Color(0x14FFFFFF)).padding(horizontal = 10.dp, vertical = 5.dp),
    ) {
        Text(text, color = Tonearm.dim, fontFamily = Tonearm.font, fontWeight = FontWeight.Medium, fontSize = 12.sp, maxLines = 1)
    }
}

/** Scrolls its content, with a fade at the bottom while more is below. */
@Composable
private fun FadingScroll(modifier: Modifier, content: @Composable () -> Unit) {
    val scroll = rememberScrollState()
    Box(modifier) {
        Column(Modifier.verticalScroll(scroll)) { content() }
        if (scroll.canScrollForward) {
            Box(
                Modifier.align(Alignment.BottomCenter).fillMaxWidth().height(36.dp)
                    .background(Brush.verticalGradient(listOf(Color.Transparent, Tonearm.raised))),
            )
        }
    }
}

/**
 * A release's notes, from the few kinds of Markdown they are written in:
 * headings with a red mark before them, bullet points with a red dot, the
 * opening paragraph a little larger, **bold**, `code` and links (which show
 * as their text).
 */
@Composable
internal fun ReleaseNotes(markdown: String) {
    val blocks = remember(markdown) { markdown.lines().map { it.trim() }.filter { it.isNotEmpty() } }
    Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
        var headed = false
        for ((i, line) in blocks.withIndex()) {
            when {
                line.startsWith("#") -> {
                    headed = true
                    Row(
                        Modifier.padding(top = if (i == 0) 0.dp else 10.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Box(Modifier.size(4.dp, 18.dp).clip(Tonearm.barShape).background(Tonearm.accent))
                        Text(
                            inline(line.trimStart('#').trim()),
                            color = Tonearm.text, fontFamily = Tonearm.font, fontWeight = FontWeight.Bold, fontSize = 17.sp,
                            modifier = Modifier.padding(start = 10.dp),
                        )
                    }
                }
                line.startsWith("- ") || line.startsWith("* ") -> Row {
                    Box(Modifier.padding(top = 8.dp, end = 12.dp).size(6.dp).clip(CircleShape).background(Tonearm.accent))
                    Text(inline(line.drop(2)), color = Tonearm.dim, fontFamily = Tonearm.font, fontSize = 14.sp, lineHeight = 21.sp)
                }
                // The opening, before any heading: what the release is about.
                !headed -> Text(
                    inline(line), color = Tonearm.text, fontFamily = Tonearm.font, fontSize = 15.sp, lineHeight = 22.sp,
                )
                else -> Text(inline(line), color = Tonearm.dim, fontFamily = Tonearm.font, fontSize = 14.sp, lineHeight = 21.sp)
            }
        }
    }
}


private val link = Regex("""\[([^\]]+)]\([^)]*\)""")

/** A line's **bold** in the text colour and weight; links become their text
 *  and `code` loses its backticks. */
private fun inline(text: String): AnnotatedString {
    val plain = link.replace(text) { it.groupValues[1] }.replace("`", "")
    return buildAnnotatedString {
        val parts = plain.split("**")
        for ((i, part) in parts.withIndex()) {
            if (i % 2 == 1 && i < parts.size - 1) {
                withStyle(SpanStyle(color = Tonearm.text, fontWeight = FontWeight.SemiBold)) { append(part) }
            } else {
                append(part)
            }
        }
    }
}
