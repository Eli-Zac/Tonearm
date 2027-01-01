package app.tonearm

import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.tween
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.gestures.detectHorizontalDragGestures
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.geometry.RoundRect
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.drawText
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import uniffi.tonearm_android.Item
import uniffi.tonearm_android.ListeningPage
import uniffi.tonearm_android.ListeningStats
import uniffi.tonearm_android.StatBar
import uniffi.tonearm_android.StatRow
import uniffi.tonearm_android.Tonearm as Core

/** The listening stats page's route id, in a tab's stack like any page. */
const val LISTENING_ROUTE = "tonearm:listening"

/** Listening stats, opened from the profile, as the desktop's. */
@Composable
fun ListeningScreen(core: Core, actions: Actions, onBack: () -> Unit) {
    val scope = rememberCoroutineScope()
    var period by rememberSaveable { mutableIntStateOf(1) }
    var shown by remember { mutableStateOf<ListeningStats?>(null) }
    // Counts up as plays come in from other devices and Last.fm.
    var news by remember { mutableIntStateOf(0) }
    val page = remember(core) {
        { asked: Int ->
            object : ListeningPage {
                override fun show(stats: ListeningStats) {
                    // Not when another period was picked meanwhile.
                    scope.launch { if (period == asked) shown = stats }
                }

                override fun more() {
                    scope.launch { news++ }
                }
            }
        }
    }
    LaunchedEffect(core) { withContext(Dispatchers.IO) { core.listeningCatchUp(page(period)) } }
    // What was showing stays until the period picked is added up.
    LaunchedEffect(period, news) {
        val asked = period
        withContext(Dispatchers.IO) { core.listeningShow(asked.toUInt(), page(asked)) }
    }

    // One known only from Last.fm is looked up on YouTube Music first.
    fun pick(item: Item) {
        scope.launch {
            withContext(Dispatchers.IO) { runCatching { core.listeningFound(item) } }
                .onSuccess { actions.tap(it) }
                .onFailure { actions.notify(it.message ?: "Couldn't find ${item.title}") }
        }
    }

    val scroll = rememberScrollState()
    Box(Modifier.fillMaxSize()) {
        Column(
            Modifier.fillMaxSize().verticalScroll(scroll).statusBarsPadding()
                .padding(top = 56.dp, bottom = 24.dp + LocalUnderPlayer.current),
            verticalArrangement = Arrangement.spacedBy(28.dp),
        ) {
            Column(Modifier.padding(horizontal = 16.dp), verticalArrangement = Arrangement.spacedBy(14.dp)) {
                Title("Listening stats", size = 28.sp, weight = FontWeight.ExtraBold)
                Dim(shown?.note.orEmpty(), 14.sp, lines = 5)
                PeriodChips(period) { period = it }
            }
            Column(Modifier.padding(horizontal = 16.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                repeat(2) { line ->
                    Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                        repeat(2) { i ->
                            val tile = shown?.tiles?.getOrNull(line * 2 + i)
                            StatTile(tile?.value, tile?.label.orEmpty(), Modifier.weight(1f))
                        }
                    }
                }
            }
            StatsChart(shown?.bars.orEmpty(), shown?.average.orEmpty(), Modifier.padding(horizontal = 16.dp))
            shown?.let {
                StatList("Top songs", it.songs, actions, ::pick)
                StatList("Top artists", it.artists, actions, ::pick)
                StatList("Top albums", it.albums, actions, ::pick)
            }
        }
        StatusBar(scroll.value > 0)
        BackButton(onBack)
    }
}

/**
 * Minutes heard as bars, a day, a month or a year each. The line over them
 * says the average, or the time of the bar a finger picked: a tap picks one
 * and a second tap lets go of it; a drag along the chart goes through them.
 */
@Composable
private fun StatsChart(bars: List<StatBar>, average: String, modifier: Modifier) {
    var at by remember(bars) { mutableStateOf<Int?>(null) }
    val picked = at?.let { bars.getOrNull(it) }
    val rest by animateFloatAsState(if (picked == null) 1f else 0.4f, tween(120), label = "bars")
    val words = rememberTextMeasurer()
    val style = TextStyle(color = Tonearm.dim, fontFamily = Tonearm.font, fontSize = 12.sp)
    Column(modifier.fillMaxWidth()) {
        Row(Modifier.fillMaxWidth().height(lineHeight(28)), verticalAlignment = Alignment.CenterVertically) {
            Title(picked?.time ?: average, figures = true)
            Dim(picked?.name.orEmpty(), 14.sp, modifier = Modifier.weight(1f).wrapContentWidth(Alignment.End).padding(start = 12.dp))
        }
        Canvas(
            Modifier.fillMaxWidth().height(172.dp)
                .pointerInput(bars) {
                    detectTapGestures { place ->
                        val bar = barAt(place.x, size.width, bars.size)
                        at = bar.takeIf { it != at }
                    }
                }
                .pointerInput(bars) {
                    detectHorizontalDragGestures { change, _ -> at = barAt(change.position.x, size.width, bars.size) }
                },
        ) {
            val plot = size.height - 32.dp.toPx()
            drawLine(Tonearm.line, Offset(0f, plot), Offset(size.width, plot), 1.dp.toPx())
            if (bars.isEmpty()) return@Canvas
            val gap = 3.dp.toPx()
            val wide = ((size.width + gap) / bars.size - gap).coerceIn(2.dp.toPx(), 36.dp.toPx())
            // From one bar to the next, the first and last on the chart's edges.
            val step = if (bars.size > 1) (size.width - wide) / (bars.size - 1) else 0f
            val round = CornerRadius(minOf(4.dp.toPx(), wide / 3))
            var labelled = 0f
            bars.forEachIndexed { i, bar ->
                val middle = wide / 2 + step * i
                if (bar.share > 0f) {
                    val tall = maxOf(3.dp.toPx(), plot * bar.share)
                    val box = Rect(Offset(middle - wide / 2, plot - tall), Size(wide, tall))
                    drawPath(
                        Path().apply { addRoundRect(RoundRect(box, topLeft = round, topRight = round)) },
                        Tonearm.accent,
                        alpha = if (i == at) 1f else rest,
                    )
                }
                if (bar.label.isNotEmpty()) {
                    val label = words.measure(bar.label, style)
                    // The ones at the ends stay inside the chart.
                    val x = (middle - label.size.width / 2).coerceIn(0f, size.width - label.size.width)
                    // One with no room after the last is left out.
                    if (labelled == 0f || x >= labelled) {
                        drawText(label, topLeft = Offset(x, plot + 10.dp.toPx()))
                        labelled = x + label.size.width + 6.dp.toPx()
                    }
                }
            }
        }
    }
}

private fun barAt(x: Float, width: Int, bars: Int): Int? =
    if (bars == 0) null else (x / width * bars).toInt().coerceIn(0, bars - 1)

/** A top list: each row's place, the shared [ArtRow], and how often it was
 *  played. A tap plays a song or opens a page; a long press is its menu. */
@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun StatList(title: String, rows: List<StatRow>, actions: Actions, onPick: (Item) -> Unit) {
    if (rows.isEmpty()) return
    Column {
        Title(title, size = 22.sp, weight = FontWeight.ExtraBold, modifier = Modifier.padding(start = 16.dp, end = 16.dp, bottom = 5.dp))
        rows.forEachIndexed { i, (item, plays) ->
            val playing = item.videoId != null && item.videoId == actions.playing
            ArtRow(
                item.title,
                item.line(),
                art = {
                    ListPlace(i + 1)
                    ItemArt(item, playing)
                },
                modifier = Modifier
                    .combinedClickable(
                        onClick = { onPick(item) },
                        // Nothing to offer for one YouTube Music has not been asked for yet.
                        onLongClick = { if (item.videoId != null || item.browseId != null) actions.menu(item) },
                    )
                    .padding(horizontal = 16.dp, vertical = 7.dp),
                current = playing,
                end = { Dim(plays, 13.sp, modifier = Modifier.padding(start = 8.dp), figures = true) },
            )
        }
    }
}
