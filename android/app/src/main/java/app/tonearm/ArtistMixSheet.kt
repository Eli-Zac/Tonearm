package app.tonearm

import androidx.activity.compose.BackHandler
import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.tween
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.slideInVertically
import androidx.compose.animation.slideOutVertically
import androidx.compose.animation.togetherWith
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.interaction.collectIsPressedAsState
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.grid.GridCells
import androidx.compose.foundation.lazy.grid.LazyVerticalGrid
import androidx.compose.foundation.lazy.grid.items
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.scale
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.drawscope.DrawScope
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.material3.Text
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import uniffi.tonearm_android.MixArtistChoice
import uniffi.tonearm_android.MixStyle
import uniffi.tonearm_android.Tonearm as Core

/**
 * Library > New > Mix, as YouTube Music's phone app has it: "Pick music", a
 * grid of the artists it suggests, big and round. A picked one dims behind
 * a ring and a tick and joins the row at the top, and a bar rises with the
 * Adjust button and Done. Adjust offers Music discovery (Familiar, Blend,
 * Discover) and filters. Done makes the mix and plays it: `onPlay` gets its
 * playlist id and a title naming the artists.
 */
@Composable
fun ArtistMixScreen(core: Core, onClose: () -> Unit, onToast: (String) -> Unit, onPlay: (String, String) -> Unit) {
    val styles = remember { uniffi.tonearm_android.mixStyles() }
    var artists by remember { mutableStateOf<List<MixArtistChoice>?>(null) }
    var failed by remember { mutableStateOf<String?>(null) }
    // In the order picked, as the row at the top shows them.
    var picked by remember { mutableStateOf(emptyList<String>()) }
    // The choice in each group: Blend ("") for Music discovery to start.
    var chosen by remember { mutableStateOf(mapOf(0u to "")) }
    var adjusting by remember { mutableStateOf(false) }
    var making by remember { mutableStateOf(false) }
    val scope = rememberCoroutineScope()
    BackHandler(enabled = adjusting) { adjusting = false }
    var attempt by remember { mutableIntStateOf(0) }
    val retry = { failed = null; attempt++; Unit }
    RetryOnline(failed != null) { retry() }
    LaunchedEffect(attempt) {
        try {
            artists = withContext(Dispatchers.IO) { core.mixArtists() }
        } catch (e: kotlinx.coroutines.CancellationException) {
            throw e
        } catch (e: Exception) {
            failed = failureText(e.message, "Couldn't load the artists")
        }
    }
    fun flip(code: String) {
        picked = if (code in picked) picked - code else picked + code
    }
    fun done() {
        val list = artists ?: return
        if (picked.isEmpty() || making) return
        val names = picked.mapNotNull { code -> list.firstOrNull { it.code == code }?.name }
        val codes = chosen.values.filter { it.isNotEmpty() }
        making = true
        scope.launch {
            try {
                val id = withContext(Dispatchers.IO) { core.makeMix(picked, codes) }
                onPlay(id, names.joinToString(", ") + " Mix")
            } catch (e: kotlinx.coroutines.CancellationException) {
                throw e
            } catch (e: Exception) {
                onToast(e.message ?: "Couldn't make the mix")
            }
            making = false
        }
    }
    Box(
        Modifier.fillMaxSize().background(PAGE)
            // Taps on the page stay on it.
            .clickable(interactionSource = remember { MutableInteractionSource() }, indication = null) {},
    ) {
        Column(Modifier.fillMaxSize().statusBarsPadding()) {
            TopBar(
                adjusting = adjusting,
                picked = picked.mapNotNull { code -> artists?.firstOrNull { it.code == code } },
                onBack = { adjusting = false },
                onUnpick = ::flip,
                onClose = onClose,
            )
            AnimatedContent(
                adjusting,
                transitionSpec = { fadeIn(tween(180)) togetherWith fadeOut(tween(120)) },
                modifier = Modifier.weight(1f),
                label = "mix page",
            ) { adjust ->
                if (adjust) {
                    Adjust(styles, chosen) { group, code ->
                        // A filter tapped again comes off; discovery always has one.
                        chosen = if (group != 0u && chosen[group] == code) chosen - group else chosen + (group to code)
                    }
                } else {
                    Grid(artists, failed, retry, picked, ::flip)
                }
            }
        }
        AnimatedVisibility(
            picked.isNotEmpty(),
            modifier = Modifier.align(Alignment.BottomCenter),
            enter = slideInVertically(tween(220)) { it } + fadeIn(tween(220)),
            exit = slideOutVertically(tween(180)) { it } + fadeOut(tween(180)),
        ) {
            BottomBar(adjusting, making, onAdjust = { adjusting = !adjusting }, onDone = ::done)
        }
    }
}

/** The page's black, a touch lighter than pure, as the phone app's. */
private val PAGE = Color(0xFF0F0F0F)

@Composable
private fun TopBar(
    adjusting: Boolean,
    picked: List<MixArtistChoice>,
    onBack: () -> Unit,
    onUnpick: (String) -> Unit,
    onClose: () -> Unit,
) {
    Row(
        Modifier.fillMaxWidth().height(72.dp).padding(start = 20.dp, end = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        when {
            adjusting -> {
                Box(Modifier.size(48.dp).clip(Tonearm.iconShape).clickable(onClick = onBack), contentAlignment = Alignment.Center) {
                    Icon(Icons.back, role = IconRole.Nav)
                }
                Title("Adjust", size = 28.sp, weight = FontWeight.Bold, modifier = Modifier.weight(1f).padding(start = 12.dp))
            }
            picked.isEmpty() -> Title("Pick music", size = 28.sp, weight = FontWeight.Bold, modifier = Modifier.weight(1f))
            // The picks in place of the title; a tap puts one back.
            else -> LazyRow(Modifier.weight(1f), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                items(picked, key = { it.code }) { artist ->
                    Box(
                        Modifier.animateItem().size(46.dp).clip(CircleShape).border(2.dp, Color.White, CircleShape)
                            .clickable { onUnpick(artist.code) }.padding(3.dp),
                    ) {
                        Art(artist.thumb, 40.dp, CircleShape)
                    }
                }
            }
        }
        Box(Modifier.size(48.dp).clip(Tonearm.iconShape).clickable(onClick = onClose), contentAlignment = Alignment.Center) {
            Canvas(Modifier.size(18.dp)) {
                val w = 2.2.dp.toPx()
                drawLine(Color.White, Offset.Zero, Offset(size.width, size.height), w, StrokeCap.Round)
                drawLine(Color.White, Offset(size.width, 0f), Offset(0f, size.height), w, StrokeCap.Round)
            }
        }
    }
}

/** The artists, three across, round, their names under them. */
@Composable
private fun Grid(artists: List<MixArtistChoice>?, failed: String?, onRetry: () -> Unit, picked: List<String>, onFlip: (String) -> Unit) {
    when {
        failed != null && artists == null -> FailedNote(failed, Modifier.fillMaxSize(), onRetry)
        else -> LazyVerticalGrid(
            GridCells.Fixed(3),
            Modifier.fillMaxSize(),
            // Room under the last row for the bar that rises.
            contentPadding = PaddingValues(start = 18.dp, end = 18.dp, top = 12.dp, bottom = 120.dp),
            horizontalArrangement = Arrangement.spacedBy(14.dp),
            verticalArrangement = Arrangement.spacedBy(22.dp),
            userScrollEnabled = artists != null,
        ) {
            if (artists == null) {
                // Bones in the grid's own shape while the names are found.
                items(12) {
                    Column(horizontalAlignment = Alignment.CenterHorizontally) {
                        Bone(Modifier.fillMaxWidth().aspectRatio(1f).outlined(CircleShape), CircleShape)
                        Bone(Modifier.padding(top = 12.dp).width(70.dp).height(14.dp))
                    }
                }
            } else {
                items(artists, key = { it.code }) { artist ->
                    ArtistCell(artist, artist.code in picked) { onFlip(artist.code) }
                }
            }
        }
    }
}

@Composable
private fun ArtistCell(artist: MixArtistChoice, on: Boolean, onClick: () -> Unit) {
    val shade by animateFloatAsState(if (on) 1f else 0f, tween(160), label = "picked")
    val press = remember { MutableInteractionSource() }
    val pressed by press.collectIsPressedAsState()
    val scale by animateFloatAsState(if (pressed) 0.95f else 1f, tween(120), label = "press")
    Column(
        Modifier.fillMaxWidth().scale(scale).clickable(interactionSource = press, indication = null, onClick = onClick),
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        BoxWithConstraints(Modifier.fillMaxWidth().aspectRatio(1f)) {
            Art(artist.thumb, maxWidth, CircleShape)
            if (shade > 0f) {
                Box(
                    Modifier.matchParentSize().alpha(shade).clip(CircleShape).background(Color(0x99000000))
                        .border(2.dp, Color.White, CircleShape),
                    contentAlignment = Alignment.Center,
                ) {
                    Canvas(Modifier.size(34.dp)) {
                        val w = 3.dp.toPx()
                        drawLine(Color.White, Offset(size.width * 0.12f, size.height * 0.52f), Offset(size.width * 0.4f, size.height * 0.8f), w, StrokeCap.Round)
                        drawLine(Color.White, Offset(size.width * 0.4f, size.height * 0.8f), Offset(size.width * 0.9f, size.height * 0.22f), w, StrokeCap.Round)
                    }
                }
            }
        }
        Text(
            artist.name, modifier = Modifier.padding(top = 10.dp), color = Tonearm.text, fontFamily = Tonearm.font,
            fontSize = 15.sp, textAlign = TextAlign.Center, maxLines = 2, lineHeight = 19.sp,
        )
    }
}

/** Adjust: Music discovery as three round buttons, then the filters. */
@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun Adjust(styles: List<MixStyle>, chosen: Map<UInt, String>, onPick: (UInt, String) -> Unit) {
    Column(
        Modifier.fillMaxSize().verticalScroll(rememberScrollState())
            .padding(start = 20.dp, end = 20.dp, top = 12.dp, bottom = 120.dp),
    ) {
        Title("Music discovery", size = 17.sp, weight = FontWeight.SemiBold, color = Tonearm.dim)
        Row(Modifier.fillMaxWidth().padding(top = 22.dp), horizontalArrangement = Arrangement.SpaceBetween) {
            styles.filter { it.group == 0u }.forEachIndexed { index, style ->
                DiscoveryButton(style.name, index, chosen[0u] == style.code) { onPick(0u, style.code) }
            }
        }
        Title("Filters", size = 17.sp, weight = FontWeight.SemiBold, color = Tonearm.dim, modifier = Modifier.padding(top = 36.dp))
        styles.filter { it.group != 0u }.groupBy { it.group }.forEach { (group, chips) ->
            FlowRow(
                Modifier.fillMaxWidth().padding(top = 16.dp),
                horizontalArrangement = Arrangement.spacedBy(10.dp),
                verticalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                chips.forEach { style -> Chip(style.name, selected = chosen[group] == style.code) { onPick(group, style.code) } }
            }
        }
    }
}

/** One of Music discovery's round buttons: rings drawn as sound spreading
 *  (from the middle for Familiar, turning for Blend, all round for
 *  Discover); the picked one lit with a pale gradient. */
@Composable
private fun DiscoveryButton(name: String, kind: Int, on: Boolean, onClick: () -> Unit) {
    Column(horizontalAlignment = Alignment.CenterHorizontally) {
        Box(
            Modifier.size(104.dp).clip(CircleShape)
                .then(
                    if (on) Modifier.background(Brush.linearGradient(listOf(Color(0xFFDDFBE9), Color(0xFFC7F3FA), Color(0xFFE3E5FF))))
                    else Modifier.border(1.5.dp, Color(0x44FFFFFF), CircleShape),
                )
                .clickable(onClick = onClick),
            contentAlignment = Alignment.Center,
        ) {
            Canvas(Modifier.size(60.dp)) { rings(kind, if (on) Color(0xFF111111) else Color(0xFFB0B0B0)) }
        }
        Title(name, size = 16.sp, weight = if (on) FontWeight.Bold else FontWeight.Medium,
            color = if (on) Tonearm.text else Tonearm.dim, modifier = Modifier.padding(top = 12.dp))
    }
}

private fun DrawScope.rings(kind: Int, color: Color) {
    val w = 1.4.dp.toPx()
    val c = Offset(size.width / 2, size.height / 2)
    drawCircle(color, radius = size.minDimension * 0.08f, center = c, style = Stroke(w))
    for (i in 1..4) {
        val r = size.minDimension * (0.12f + i * 0.09f)
        val box = Size(r * 2, r * 2)
        val at = Offset(c.x - r, c.y - r)
        when (kind) {
            // Familiar: arcs out to either side.
            0 -> {
                drawArc(color, 140f, 80f, false, at, box, style = Stroke(w, cap = StrokeCap.Round))
                drawArc(color, -40f, 80f, false, at, box, style = Stroke(w, cap = StrokeCap.Round))
            }
            // Blend: arcs turning a little more on each ring.
            1 -> {
                drawArc(color, 150f + i * 18f, 110f, false, at, box, style = Stroke(w, cap = StrokeCap.Round))
                drawArc(color, -30f + i * 18f, 110f, false, at, box, style = Stroke(w, cap = StrokeCap.Round))
            }
            // Discover: nearly whole rings, every way.
            else -> drawArc(color, i * 47f, 300f, false, at, box, style = Stroke(w, cap = StrokeCap.Round))
        }
    }
}

/** The bar at the bottom: Adjust's round button (lit while on Adjust) and
 *  a wide white Done. */
@Composable
private fun BottomBar(adjusting: Boolean, making: Boolean, onAdjust: () -> Unit, onDone: () -> Unit) {
    Row(
        Modifier.fillMaxWidth().background(Brush.verticalGradient(listOf(Color.Transparent, PAGE, PAGE)))
            .navigationBarsPadding().padding(start = 20.dp, end = 20.dp, top = 24.dp, bottom = 16.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Box(
            Modifier.size(64.dp).clip(CircleShape)
                .then(if (adjusting) Modifier.background(Color(0xFFF2F2F2)) else Modifier.border(1.5.dp, Color(0x55FFFFFF), CircleShape))
                .clickable(onClick = onAdjust),
            contentAlignment = Alignment.Center,
        ) {
            Canvas(Modifier.size(26.dp)) {
                val ink = if (adjusting) Color(0xFF111111) else Color.White
                val w = 2.dp.toPx()
                val y1 = size.height * 0.3f
                val y2 = size.height * 0.7f
                drawLine(ink, Offset(0f, y1), Offset(size.width, y1), w, StrokeCap.Round)
                drawLine(ink, Offset(0f, y2), Offset(size.width, y2), w, StrokeCap.Round)
                drawCircle(if (adjusting) Color(0xFFF2F2F2) else PAGE, size.width * 0.13f, Offset(size.width * 0.32f, y1))
                drawCircle(ink, size.width * 0.13f, Offset(size.width * 0.32f, y1), style = Stroke(w))
                drawCircle(if (adjusting) Color(0xFFF2F2F2) else PAGE, size.width * 0.13f, Offset(size.width * 0.68f, y2))
                drawCircle(ink, size.width * 0.13f, Offset(size.width * 0.68f, y2), style = Stroke(w))
            }
        }
        Spacer(Modifier.width(16.dp))
        // Stays in place while the mix is made, faded.
        Box(
            Modifier.weight(1f).height(64.dp).alpha(if (making) 0.5f else 1f).clip(Tonearm.iconShape)
                .background(Color(0xFFF2F2F2)).clickable(onClick = onDone),
            contentAlignment = Alignment.Center,
        ) {
            Text("Done", color = Color(0xFF111111), fontFamily = Tonearm.font, fontWeight = FontWeight.SemiBold, fontSize = 20.sp)
        }
    }
}
