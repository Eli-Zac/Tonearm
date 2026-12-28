package app.tonearm

import android.annotation.SuppressLint
import android.content.Context
import android.media.AudioFormat
import android.media.AudioRecord
import android.media.MediaRecorder
import android.os.Build
import android.os.VibrationEffect
import android.os.Vibrator
import android.os.VibratorManager
import androidx.activity.compose.BackHandler
import androidx.compose.animation.core.CubicBezierEasing
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.tween
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.runtime.withFrameNanos
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.RoundRect
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.layout.boundsInRoot
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.graphics.BlendMode
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.StrokeJoin
import androidx.compose.ui.graphics.BlurEffect
import androidx.compose.ui.graphics.GraphicsLayerScope
import androidx.compose.ui.graphics.TileMode
import androidx.compose.ui.graphics.drawscope.DrawScope
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.drawscope.clipPath
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import kotlinx.coroutines.Deferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.async
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive
import kotlinx.coroutines.withContext
import uniffi.tonearm_android.HeardSong
import uniffi.tonearm_android.Item
import java.io.ByteArrayOutputStream
import kotlin.math.PI
import kotlin.math.max
import kotlin.math.min
import kotlin.math.pow
import kotlin.math.sin
import kotlin.math.cos
import kotlin.math.abs
import androidx.compose.ui.graphics.drawscope.withTransform
import androidx.compose.animation.core.Animatable
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.layout.LayoutCoordinates
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.ui.graphics.lerp
import coil3.SingletonImageLoader
import coil3.request.ImageRequest
import coil3.request.SuccessResult
import coil3.request.allowHardware
import coil3.toBitmap
import kotlin.math.sqrt
import uniffi.tonearm_android.Tonearm as Core

// Search's song button, as YouTube Music's beside its search box: listens
// through the microphone and names the song playing nearby. The sound goes
// to the core (tonearm_core::recognise), which asks Shazam.
//
// The look is the one picked from the prototypes ("Light from below, with
// the wave"): light rising from the screen's bottom edge, glowing strands
// in the middle, both moving with what the microphone hears. A match
// surges the light up every edge while the strands close in to the
// middle, and the song's card opens out of where they closed.

private const val RATE = 16_000
/** Asked about every few seconds of sound, up to the longest wait. */
private const val ASK_EVERY = 3 * RATE
private const val LONGEST = 15 * RATE
/** How long the finish takes, from the match to the card. */
private const val FINISH_MS = 1200
/** The found song cover, framed by the strands. */
private val COVER = 260.dp

private val PINK = Color(0xFFFF4F6D)
private val PURPLE = Color(0xFFB65CF0)
private val VIOLET = Color(0xFF7C6CFF)
private val Settle = CubicBezierEasing(0.22f, 1f, 0.36f, 1f)

private sealed interface Listening {
    data object On : Listening
    data class Finishing(val song: HeardSong) : Listening
    data class Found(val song: HeardSong) : Listening
    data object NothingFound : Listening
    data class Failed(val message: String) : Listening
}

/** The listening screen, over everything. Its caller has the microphone
 *  permission by the time this shows. */
@Composable
fun SongListener(
    core: Core,
    /** The song as heard, and as found on YouTube Music when it was. */
    onPlay: (HeardSong, Item?) -> Unit,
    onResults: (HeardSong) -> Unit,
    onClose: () -> Unit,
) {
    val context = LocalContext.current
    var state by remember { mutableStateOf<Listening>(Listening.On) }
    var attempt by remember { mutableIntStateOf(0) }
    // What the microphone hears now, 0 to 1, set as the sound comes in.
    var heard by remember { mutableFloatStateOf(0f) }
    LaunchedEffect(attempt) {
        state = Listening.On
        buzz(context, Buzz.Start)
        val outcome = withContext(Dispatchers.IO) { listen(core) { heard = it } }
        heard = 0f
        outcome.fold(
            onSuccess = { song ->
                if (song != null) {
                    buzz(context, Buzz.Found)
                    state = Listening.Finishing(song)
                    delay(FINISH_MS.toLong())
                    state = Listening.Found(song)
                } else {
                    buzz(context, Buzz.Nothing)
                    state = Listening.NothingFound
                }
            },
            onFailure = {
                buzz(context, Buzz.Nothing)
                state = Listening.Failed(failureText(it.message, "Couldn't listen"))
            },
        )
    }

    // The drawing's own clock, every frame, and the finish's start on it.
    val light = remember { Light() }
    var now by remember { mutableFloatStateOf(0f) }
    LaunchedEffect(Unit) {
        // Seconds since the screen opened. The frame clock counts from the
        // phone's start, too large a number for a Float to keep the wave's
        // fine steps: it moved in visible jumps along its length.
        var start = -1L
        while (true) withFrameNanos { frame ->
            if (start < 0) start = frame
            now = ((frame - start) / 1_000_000L) / 1000f
            light.step(now, heard, state)
        }
    }

    val song = when (val s = state) {
        is Listening.Finishing -> s.song
        is Listening.Found -> s.song
        else -> null
    }
    // The song on YouTube Music, for Play and its moving cover.
    var match by remember { mutableStateOf<Item?>(null) }
    var motion by remember { mutableStateOf<String?>(null) }
    LaunchedEffect(song) {
        match = null
        motion = null
        val heard = song ?: return@LaunchedEffect
        val words = listOf(heard.title, heard.artist).filter { it.isNotBlank() }.joinToString(" ")
        val found = withContext(Dispatchers.IO) {
            runCatching { core.searchTab(words, 1u) }.getOrNull()
        }?.shelves?.flatMap { it.items }?.firstOrNull { it.videoId != null }
        match = found
        val id = found?.videoId ?: return@LaunchedEffect
        motion = withContext(Dispatchers.IO) {
            runCatching { if (core.animatedCovers()) core.animatedCover(id) else null }.getOrNull()
        }
    }
    // The cover, for the wash behind and the light's colours.
    val cover = song?.cover?.ifEmpty { null } ?: match?.thumb
    LaunchedEffect(cover) {
        light.theme = null
        if (cover != null) light.theme = coverColours(context, cover)
    }
    val washShown by animateFloatAsState(if (song != null) 1f else 0f, tween(1400, easing = Settle), label = "wash")
    val askShown by animateFloatAsState(if (state == Listening.On) 1f else 0f, tween(450, easing = Settle), label = "ask")
    val cardShown by animateFloatAsState(if (state is Listening.Found) 1f else 0f, tween(700, easing = Settle), label = "card")
    val missShown by animateFloatAsState(
        if (state == Listening.NothingFound || state is Listening.Failed) 1f else 0f,
        tween(450, easing = Settle), label = "miss",
    )

    Dialog(
        onDismissRequest = onClose,
        properties = DialogProperties(usePlatformDefaultWidth = false, decorFitsSystemWindows = false),
    ) {
        BackHandler(onBack = onClose)
        // A sheet over Search, as YouTube Music's: it slides up from the
        // foot, and pulled down by anywhere on it, it slides off and closes.
        val enter = remember { Animatable(1f) }
        LaunchedEffect(Unit) { enter.animateTo(0f, tween(420, easing = Settle)) }
        Box(Modifier.fillMaxSize().drawBehind { drawRect(Color.Black.copy(alpha = 0.5f * (1f - enter.value))) }) {
          Box(
            Modifier.fillMaxSize().statusBarsPadding().padding(top = 10.dp)
                .graphicsLayer { translationY = enter.value * size.height },
          ) {
           DragToClose(true, onClose) {
            Box(
                Modifier.fillMaxSize()
                    .clip(Tonearm.sheetShape)
                    .background(Tonearm.bg)
            ) {
            // Once found, Now playing's flowing wash of the cover's colours
            // fades in under the light.
            if (song != null && cover != null) {
                FlowingBackdrop(cover, Modifier.fillMaxSize().graphicsLayer { alpha = washShown })
            }
            // Each layer reads the clock, so it draws again every frame. The
            // glows are real blurs where Android has them (12 and up).
            Canvas(Modifier.fillMaxSize()) {
                now.let { }
                light.pool(this)
            }
            Blurred({ now.let { }; 36f }) { now.let { }; light.blobs(this) }
            Blurred({ now.let { }; light.edgeWidthDp * 0.9f }) { now.let { }; light.edge(this, light.edgeWidthDp * 1.4f, 0.5f) }
            Blurred({ now.let { }; light.edgeWidthDp * 0.25f }) { now.let { }; light.edge(this, light.edgeWidthDp * 0.5f, 0.55f) }
            Blurred({ now.let { }; 14f }) { now.let { }; light.strands(this, glow = true) }
            Canvas(Modifier.fillMaxSize()) {
                now.let { }
                light.strands(this, glow = false)
            }

            // What it asks for, sliding up and away once it has an answer.
            Column(
                Modifier.fillMaxWidth().padding(top = 200.dp, start = 36.dp, end = 36.dp)
                    .graphicsLayer { alpha = askShown; translationY = (1f - askShown) * -24.dp.toPx() },
                horizontalAlignment = Alignment.CenterHorizontally,
            ) {
                Heading("Play a song near your phone")
                Spacer(Modifier.height(12.dp))
                Line("Listening…")
            }

            // Nothing found, or it couldn't listen.
            if (missShown > 0f) {
                Column(
                    Modifier.fillMaxWidth().padding(top = 200.dp, start = 36.dp, end = 36.dp)
                        .graphicsLayer { alpha = missShown; translationY = (1f - missShown) * 24.dp.toPx() },
                    horizontalAlignment = Alignment.CenterHorizontally,
                ) {
                    Heading((state as? Listening.Failed)?.message ?: "No song found")
                    Spacer(Modifier.height(12.dp))
                    // Its room is kept, so the button stays put.
                    Line(if (state is Listening.Failed) "" else "Try again a little closer to the music.")
                    Spacer(Modifier.height(28.dp))
                    Pill("Try again", primary = true) { attempt++ }
                }
            }

            // The song. Laid out from the finish's start, unseen, so the
            // strands know where its cover goes and wrap into a frame round
            // it; the cover then opens inside the frame.
            if (song != null) {
                Column(
                    Modifier.fillMaxWidth().padding(top = 150.dp, start = 24.dp, end = 24.dp),
                    horizontalAlignment = Alignment.CenterHorizontally,
                ) {
                    Box(Modifier.size(COVER)) {
                        Box(
                            Modifier.fillMaxSize()
                                .graphicsLayer {
                                    alpha = cardShown
                                    val s = 0.9f + 0.1f * cardShown
                                    scaleX = s
                                    scaleY = s
                                }
                                .clip(Tonearm.artShape(COVER)).outlined(Tonearm.artShape(COVER)).background(Tonearm.raised),
                        ) {
                            Art(song.cover.ifEmpty { match?.thumb }, COVER, androidx.compose.ui.graphics.RectangleShape)
                            // The album's moving cover, as Now playing shows it.
                            motion?.let { MotionCover(it, Modifier.fillMaxSize()) }
                        }
                        // Play, the app's round red button, on the cover's
                        // corner as on a page's art.
                        Box(
                            Modifier.align(Alignment.BottomEnd).padding(12.dp)
                                .graphicsLayer {
                                    alpha = cardShown
                                    val s = 0.6f + 0.4f * cardShown
                                    scaleX = s
                                    scaleY = s
                                },
                        ) {
                            RoundButton(Icons.play, accent = true, size = 56.dp) { onPlay(song, match) }
                        }
                    }
                    Column(
                        Modifier.fillMaxWidth().graphicsLayer {
                            alpha = cardShown
                            translationY = (1f - cardShown) * 30.dp.toPx()
                        },
                        horizontalAlignment = Alignment.CenterHorizontally,
                    ) {
                        Spacer(Modifier.height(28.dp))
                        Text(
                            "FOUND IT", color = Color(0xFFFF8FA3), fontFamily = Tonearm.font,
                            fontWeight = FontWeight.SemiBold, fontSize = 13.sp, letterSpacing = 1.sp,
                        )
                        Spacer(Modifier.height(8.dp))
                        // One line, sliding along when too long, as Now playing's.
                        OneLine(
                            song.title,
                            TextStyle(
                                color = Tonearm.text, fontFamily = Tonearm.font,
                                fontWeight = FontWeight.ExtraBold, fontSize = 22.sp, lineHeight = 28.sp,
                            ),
                        )
                        if (song.artist.isNotBlank()) {
                            Spacer(Modifier.height(4.dp))
                            OneLine(song.artist, TextStyle(color = Tonearm.dim, fontFamily = Tonearm.font, fontSize = 17.sp))
                        }
                    }
                }
                // Listening again, or every result for it, side by side at
                // the foot of the screen.
                Row(
                    Modifier.align(Alignment.BottomCenter).navigationBarsPadding().padding(bottom = 40.dp)
                        .graphicsLayer { alpha = cardShown; translationY = (1f - cardShown) * 30.dp.toPx() },
                    horizontalArrangement = Arrangement.spacedBy(10.dp),
                ) {
                    Pill("Retry", primary = false, glyph = Icons.repeat) { attempt++ }
                    Pill("All results", primary = false, glyph = Icons.search) { onResults(song) }
                }
            }
            // The sheet's handle.
            GrabBar(Modifier.align(Alignment.TopCenter).padding(top = 10.dp), Color.White.copy(alpha = 0.35f))
            }
           }
          }
        }
    }
}

/** Whether Android can blur a layer: 12 and up. */
private val CAN_BLUR = Build.VERSION.SDK_INT >= 31

/** A full screen layer drawn by `draw`, blurred by `radiusDp`, read every
 *  frame. Without blurring, `draw` is asked for a stack of soft strokes
 *  by the drawing itself (see [Light.edge]). */
@Composable
private fun Blurred(radiusDp: () -> Float, draw: DrawScope.() -> Unit) {
    Canvas(
        Modifier.fillMaxSize().graphicsLayer {
            outOfFocus(radiusDp().dp)
        },
    ) { draw() }
}

/** Blurs the layer by `radius`, where Android can. */
internal fun GraphicsLayerScope.outOfFocus(radius: Dp) {
    val r = radius.toPx()
    renderEffect = if (CAN_BLUR && r > 0.5f) BlurEffect(r, r, TileMode.Decal) else null
}

/** A cover's colour as a whole, dark enough to have white words on it, as
 *  the desktop's page tint. `null` when the cover can't be loaded. */
internal suspend fun coverTint(context: Context, cover: String): Color? = withContext(Dispatchers.IO) {
    runCatching {
        val request = ImageRequest.Builder(context).data(cover).size(48).allowHardware(false).build()
        val bitmap = (SingletonImageLoader.get(context).execute(request) as? SuccessResult)?.image?.toBitmap()
            ?: return@runCatching null
        val px = IntArray(bitmap.width * bitmap.height)
        bitmap.getPixels(px, 0, bitmap.width, 0, 0, bitmap.width, bitmap.height)
        fun mean(shift: Int) = px.sumOf { (it shr shift) and 0xFF } / px.size
        val hsv = FloatArray(3)
        android.graphics.Color.RGBToHSV(mean(16), mean(8), mean(0), hsv)
        hsv[2] = hsv[2].coerceIn(0.22f, 0.45f)
        Color(android.graphics.Color.HSVToColor(hsv))
    }.getOrNull()
}

/** Three glowing colours from a cover, to light with: its most vivid
 *  colour, the next most vivid hue apart from it, and a third between or
 *  beside them, each made bright enough to glow. A grey cover glows in
 *  silver and white. `null` when the cover can't be loaded. */
internal suspend fun coverColours(context: Context, cover: String): List<Color>? = withContext(Dispatchers.IO) {
    runCatching {
        val request = ImageRequest.Builder(context).data(cover).size(48).allowHardware(false).build()
        val bitmap = (SingletonImageLoader.get(context).execute(request) as? SuccessResult)?.image?.toBitmap()
            ?: return@runCatching null
        val px = IntArray(bitmap.width * bitmap.height)
        bitmap.getPixels(px, 0, bitmap.width, 0, 0, bitmap.width, bitmap.height)
        // Twelve hue bins, each weighed by how vivid its pixels are.
        val bins = 12
        val weight = FloatArray(bins)
        val sumH = FloatArray(bins)
        val hsv = FloatArray(3)
        var vivid = 0f
        for (p in px) {
            android.graphics.Color.colorToHSV(p, hsv)
            val w = hsv[1] * hsv[2] * hsv[2]
            val bin = ((hsv[0] / 360f) * bins).toInt().coerceIn(0, bins - 1)
            weight[bin] += w
            sumH[bin] += hsv[0] * w
            vivid += w
        }
        fun glow(hue: Float, s: Float, v: Float) =
            Color(android.graphics.Color.HSVToColor(floatArrayOf(((hue % 360f) + 360f) % 360f, s, v)))
        if (vivid / px.size < 0.04f) {
            return@runCatching listOf(Color(0xFFE8E8F0), Color(0xFFB8BCC8), Color(0xFF8C90A0))
        }
        val first = weight.indices.maxBy { weight[it] }
        val hue1 = sumH[first] / weight[first]
        // The next strongest hue at least 60° round from the first.
        val second = weight.indices
            .filter { val d = abs(it - first) % bins; minOf(d, bins - d) >= 2 }
            .maxByOrNull { weight[it] }
            ?.takeIf { weight[it] > weight[first] * 0.12f }
        val hue2 = second?.let { sumH[it] / weight[it] } ?: (hue1 + 40f)
        listOf(glow(hue1, 0.75f, 1f), glow(hue2, 0.65f, 0.95f), glow((hue1 + hue2) / 2f + 20f, 0.6f, 0.85f))
    }.getOrNull()
}

/** Text on one line: centred when it fits, sliding along when not. */
@Composable
private fun OneLine(text: String, style: TextStyle) {
    val measurer = rememberTextMeasurer()
    BoxWithConstraints(Modifier.fillMaxWidth(), contentAlignment = Alignment.Center) {
        val room = constraints.maxWidth
        val width = remember(text, style) { measurer.measure(text, style, maxLines = 1, softWrap = false).size.width }
        if (width <= room) Text(text, style = style, maxLines = 1, softWrap = false)
        else Marquee(text, style, Modifier.fillMaxWidth())
    }
}

@Composable
private fun Heading(text: String) = Text(
    text, color = Tonearm.text, fontFamily = Tonearm.font, fontWeight = FontWeight.ExtraBold,
    fontSize = 30.sp, lineHeight = 36.sp, textAlign = TextAlign.Center,
)

@Composable
private fun Line(text: String) = Text(
    text, color = Tonearm.dim, fontFamily = Tonearm.font, fontSize = 16.sp, textAlign = TextAlign.Center,
)

@Composable
private fun Pill(label: String, primary: Boolean, glyph: String? = null, onClick: () -> Unit) {
    Row(
        Modifier.height(48.dp).clip(Tonearm.iconShape)
            .background(if (primary) PINK else Tonearm.raised)
            .clickable(onClick = onClick).padding(start = if (glyph != null) 18.dp else 24.dp, end = 24.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        if (glyph != null) {
            Icon(glyph, role = IconRole.Small, tone = IconTone.Strong)
            Spacer(Modifier.width(8.dp))
        }
        Text(label, color = Color.White, fontFamily = Tonearm.font, fontWeight = FontWeight.Bold, fontSize = 16.sp)
    }
}

/** The light and the strands: smoothed every frame from what the
 *  microphone hears, and the finish's progress. */
private class Light {
    var lv = 0f
    var t = 0f
    /** 0 while listening, rising to 1 across the finish. */
    var finish = 0f
    var finishAt = -1f
    var settled = false
    /** The found song's cover colours, once picked: the light turns to them. */
    var theme: List<Color>? = null
    /** How far the light has turned to them, eased each frame. */
    private var tint = 0f
    private val glowA get() = theme?.let { lerp(PINK, it[0], tint) } ?: PINK
    private val glowB get() = theme?.let { lerp(PURPLE, it[1], tint) } ?: PURPLE
    private val glowC get() = theme?.let { lerp(VIOLET, it[2], tint) } ?: VIOLET

    fun step(now: Float, heard: Float, state: Listening) {
        t = now
        val finishing = state is Listening.Finishing || state is Listening.Found
        if (finishing && finishAt < 0f) finishAt = now
        if (!finishing) finishAt = -1f
        finish = if (finishAt < 0f) 0f else min(1f, (now - finishAt) / (FINISH_MS / 1000f))
        settled = state is Listening.Found
        val listening = if (finishAt < 0f) 1f else max(0f, 1f - ease(finish) * 1.4f)
        val quiet = state == Listening.NothingFound || state is Listening.Failed
        lv += ((if (quiet) 0f else heard) * listening - lv) * 0.25f
        tint += ((if (finishing && theme != null) 1f else 0f) - tint) * 0.05f
    }

    private fun ease(x: Float) = 1f - (1f - x).pow(3)
    private fun easeInOut(x: Float) = if (x < 0.5f) 4f * x * x * x else 1f - (-2f * x + 2f).pow(3) / 2f

    // The surge: up every edge at the start of the finish, then settling.
    private val surge get() = sin(PI.toFloat() * min(1f, finish * 1.25f))
    private val after get() = if (settled) 0.35f + 0.08f * sin(t * 2f) else 0f
    /** How far the light has settled to the foot of the screen: 0 while
     *  listening, 1 once a song is found, staying. */
    private val fill get() = if (finishAt < 0f) 0f else ease(finish)
    /** How wide the edge's light is, in dp, for its blur too. */
    val edgeWidthDp get() = 14f + lv * 30f + surge * 34f + after * 10f

    /** The light along the screen's rounded edge, `strokeDp` wide, rising
     *  from the bottom as far as the sound reaches. Blurred by its layer;
     *  without blurring, a stack of fainter, wider strokes stands in. */
    fun edge(d: DrawScope, strokeDp: Float, strength: Float) = with(d) {
        val w = size.width
        val h = size.height
        // Listening, it climbs the sides as far as the sound
        // reaches, never to the top; found, it sinks back to lie along the
        // foot of the screen, breathing there.
        val listened = min(0.7f, 0.25f + lv * 0.5f)
        val rest = 0.13f + after * 0.08f
        val reach = listened + (rest - listened) * fill
        val clear = glowC.copy(alpha = 0f)
        val paint = Brush.verticalGradient(
            0f to glowA,
            reach * 0.5f to glowB,
            reach to clear,
            1f to clear,
            startY = h,
            endY = 0f,
        )
        val edge = Path().apply {
            addRoundRect(RoundRect(0f, 0f, w, h, CornerRadius(32.dp.toPx())))
        }
        val width = strokeDp.dp.toPx()
        if (CAN_BLUR) {
            drawPath(edge, paint, alpha = strength, style = Stroke(width))
        } else {
            clipPath(edge) {
                for (k in 23 downTo 0) {
                    drawPath(edge, paint, alpha = strength * 0.07f, style = Stroke(width * (0.3f + k * 0.12f)))
                }
            }
        }
    }

    /** The glow at the foot: soft clouds of the light's colours along the foot of
     *  the screen, drifting side to side past each other and swelling with
     *  the sound. Its layer blurs them into one wash. */
    fun blobs(d: DrawScope) = with(d) {
        val w = size.width
        val h = size.height
        val colours = arrayOf(glowA, glowB, glowC, glowA)
        val tall = (70f + lv * 150f + surge * 110f + after * 40f).dp.toPx()
        for (k in colours.indices) {
            val drift = sin(t * (0.5f + k * 0.13f) + k * 1.7f) * w * 0.12f
            val cx = w * (0.12f + k * 0.25f) + drift
            val wide = w * (0.3f + 0.05f * sin(t * 0.9f + k)) * (1f + lv * 0.3f)
            val ry = tall * (0.8f + 0.25f * sin(t * 1.3f + k * 2.1f))
            val centre = Offset(cx, h + ry * 0.15f)
            // A circle's soft light, squashed flat along the edge.
            withTransform({ scale(1f, ry / wide, centre) }) {
                drawCircle(
                    Brush.radialGradient(
                        listOf(colours[k].copy(alpha = 0.75f), colours[k].copy(alpha = 0.3f), colours[k].copy(alpha = 0f)),
                        center = centre,
                        radius = wide,
                    ),
                    radius = wide,
                    center = centre,
                    blendMode = BlendMode.Plus,
                )
            }
        }
    }

    /** A pool of light rising from the bottom. */
    fun pool(d: DrawScope) = with(d) {
        val radius = (260f + lv * 160f + surge * 260f + after * 60f).dp.toPx()
        drawRect(
            Brush.radialGradient(
                listOf(glowA.copy(alpha = 0.33f), glowA.copy(alpha = 0.12f), glowA.copy(alpha = 0f)),
                center = Offset(size.width / 2f, size.height + 40.dp.toPx()),
                radius = radius,
            ),
        )
    }

    /** The strands in the middle, in the light's colours: the glow pass
     *  wide (its layer blurs it), the other thin and sharp. On finishing each
     *  strand, one just after another, gives a last swell, then draws in
     *  from both ends to the middle, flattening and fading away. */
    fun strands(d: DrawScope, glow: Boolean) = with(d) {
        val w = size.width
        val h = size.height
        val full = w - 40.dp.toPx()
        val cy = h * 0.5f
        val amp0 = 6.dp.toPx()
        val ampLv = 90.dp.toPx()
        val swell = 40.dp.toPx()
        val strands = arrayOf(
            // How often it waves, how fast, how high, how thick.
            floatArrayOf(1.6f, 7.5f, 1f, 3f),
            floatArrayOf(2.3f, -5.5f, 0.7f, 2.4f),
            floatArrayOf(3.1f, 9.5f, 0.45f, 1.8f),
        )
        val round = { width: Float -> Stroke(width, cap = StrokeCap.Round, join = StrokeJoin.Round) }
        strands.forEachIndexed { n, s ->
            // Each strand a little after the one before.
            val lag = n * 0.08f
            val out = if (finishAt < 0f) 0f else easeInOut(((finish - lag) / (0.8f - lag)).coerceIn(0f, 1f))
            if (out >= 1f) return@forEachIndexed
            val span = full * (1f - out)
            val x0 = (w - span) / 2f
            // The swell, at the start of going, as the match lands.
            val height = (amp0 + lv * ampLv + swell * sin(PI.toFloat() * min(1f, out * 2.5f))) * (1f - out)
            val fade = (1f - out).pow(1.5f)
            val brush = Brush.horizontalGradient(listOf(glowB, glowA, glowB), startX = x0, endX = x0 + span)
            val path = Path()
            for (i in 0..240) {
                val u = i / 240f
                val wave = sin(u * PI.toFloat() * 2f * s[0] + t * s[1])
                val taper = sin(PI.toFloat() * u).let { it * it }
                val x = x0 + u * span
                val y = cy + wave * taper * s[2] * height
                if (i == 0) path.moveTo(x, y) else path.lineTo(x, y)
            }
            val sw = s[3].dp.toPx()
            if (glow) {
                // Blurred by its layer; without blurring, two soft passes.
                if (CAN_BLUR) {
                    drawPath(path, brush, alpha = 0.7f * fade, style = round(sw * 4f), blendMode = BlendMode.Plus)
                } else {
                    drawPath(path, brush, alpha = 0.12f * fade, style = round(sw * 6f), blendMode = BlendMode.Plus)
                    drawPath(path, brush, alpha = 0.25f * fade, style = round(sw * 3f), blendMode = BlendMode.Plus)
                }
            } else {
                drawPath(path, brush, alpha = fade, style = round(sw), blendMode = BlendMode.Plus)
            }
        }
    }
}


/** Four rounded bars, as a sound wave: the song button's icon. */
@Composable
fun SoundBars(level: Float, modifier: Modifier = Modifier, color: Color = Color.White) {
    val rest = floatArrayOf(0.45f, 0.85f, 1f, 0.6f)
    Canvas(modifier) {
        val bar = size.width / 7f
        for (i in 0 until 4) {
            val bh = size.height * (rest[i] * (0.55f + 0.45f * level.coerceIn(0f, 1f))).coerceAtMost(1f)
            drawRoundRect(
                color,
                topLeft = Offset(bar * i * 2, (size.height - bh) / 2f),
                size = androidx.compose.ui.geometry.Size(bar, bh),
                cornerRadius = CornerRadius(bar / 2f),
            )
        }
    }
}

private enum class Buzz { Start, Found, Nothing }

/** A light tap as it starts listening, a firm double tap when a song is
 *  found, a soft buzz when none is. */
private fun buzz(context: Context, kind: Buzz) {
    val vibrator = if (Build.VERSION.SDK_INT >= 31) {
        context.getSystemService(VibratorManager::class.java)?.defaultVibrator
    } else {
        @Suppress("DEPRECATION")
        context.getSystemService(Vibrator::class.java)
    } ?: return
    if (!vibrator.hasVibrator()) return
    val effect = if (Build.VERSION.SDK_INT >= 29) {
        when (kind) {
            Buzz.Start -> VibrationEffect.createPredefined(VibrationEffect.EFFECT_TICK)
            Buzz.Found -> VibrationEffect.createPredefined(VibrationEffect.EFFECT_DOUBLE_CLICK)
            Buzz.Nothing -> VibrationEffect.createOneShot(70, 70)
        }
    } else {
        when (kind) {
            Buzz.Start -> VibrationEffect.createOneShot(12, VibrationEffect.DEFAULT_AMPLITUDE)
            Buzz.Found -> VibrationEffect.createWaveform(longArrayOf(0, 18, 60, 40), -1)
            Buzz.Nothing -> VibrationEffect.createOneShot(70, 70)
        }
    }
    runCatching { vibrator.vibrate(effect) }
}

/** Records up to 15 seconds and asks the core about it every 3, stopping
 *  at the first match. `null` when nothing matched; a failure when the
 *  microphone couldn't be opened, or no ask got through. */
@SuppressLint("MissingPermission")
private suspend fun listen(core: Core, onLevel: (Float) -> Unit): Result<HeardSong?> = coroutineScope {
    val min = AudioRecord.getMinBufferSize(RATE, AudioFormat.CHANNEL_IN_MONO, AudioFormat.ENCODING_PCM_16BIT)
    val record = try {
        AudioRecord(MediaRecorder.AudioSource.MIC, RATE, AudioFormat.CHANNEL_IN_MONO, AudioFormat.ENCODING_PCM_16BIT, maxOf(min, RATE))
    } catch (e: Exception) {
        return@coroutineScope Result.failure(Exception("The microphone isn't available"))
    }
    if (record.state != AudioRecord.STATE_INITIALIZED) {
        record.release()
        return@coroutineScope Result.failure(Exception("The microphone isn't available"))
    }
    val pcm = ByteArrayOutputStream(LONGEST * 2)
    // 25ms at a time, so the light follows the sound closely.
    val chunk = ShortArray(RATE / 40)
    var total = 0
    var nextAsk = ASK_EVERY
    var asking: Deferred<Result<HeardSong?>>? = null
    var found: HeardSong? = null
    var answered = 0
    var lastError: Throwable? = null
    fun take(result: Result<HeardSong?>) {
        result.onSuccess { found = it; answered++ }.onFailure { lastError = it }
    }
    record.startRecording()
    try {
        while (isActive && found == null && total < LONGEST) {
            val n = record.read(chunk, 0, chunk.size)
            if (n <= 0) break
            var sum = 0.0
            for (i in 0 until n) {
                val s = chunk[i].toInt()
                pcm.write(s and 0xff)
                pcm.write((s shr 8) and 0xff)
                sum += s.toDouble() * s
            }
            total += n
            // Eased up, so quiet sound still moves the light.
            onLevel(sqrt((sqrt(sum / n) / 6000.0).coerceIn(0.0, 1.0)).toFloat())
            asking?.takeIf { it.isCompleted }?.let { take(it.await()); asking = null }
            if (found == null && asking == null && total >= nextAsk) {
                val sound = pcm.toByteArray()
                asking = async(Dispatchers.IO) { runCatching { core.recogniseSong(sound) } }
                nextAsk = total + ASK_EVERY
            }
        }
    } finally {
        record.stop()
        record.release()
    }
    onLevel(0f)
    // The last ask, sent as the time ran out.
    asking?.let { if (found == null) take(it.await()) else it.cancel() }
    // The sound after the last ask, looked at once more with the rest.
    if (found == null && isActive && total > nextAsk - ASK_EVERY) {
        take(runCatching { core.recogniseSong(pcm.toByteArray()) })
    }
    val error = lastError
    when {
        found != null -> Result.success(found)
        // Only when no ask got through, as with no connection.
        error != null && answered == 0 -> Result.failure(Exception(error.message ?: "Couldn't reach the song search"))
        else -> Result.success(null)
    }
}
