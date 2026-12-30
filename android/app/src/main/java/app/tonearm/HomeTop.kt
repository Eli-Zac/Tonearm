package app.tonearm

import android.content.Context
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.BitmapShader
import android.graphics.BlurMaskFilter
import android.graphics.ComposeShader
import android.graphics.LinearGradient
import android.graphics.Matrix
import android.graphics.Paint
import android.graphics.PorterDuff
import android.graphics.PorterDuffXfermode
import android.graphics.Shader
import android.os.SystemClock
import androidx.compose.animation.core.LinearEasing
import androidx.compose.animation.core.animate
import androidx.compose.animation.core.tween
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.LocalTextStyle
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.BlendMode
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ColorFilter
import androidx.compose.ui.graphics.CompositingStrategy
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asAndroidBitmap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.drawscope.DrawScope
import androidx.compose.ui.graphics.drawscope.clipRect
import androidx.compose.ui.graphics.drawscope.withTransform
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.graphics.nativeCanvas
import androidx.compose.ui.input.pointer.PointerEventPass
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.findRootCoordinates
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.layout.positionInWindow
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.text.TextLayoutResult
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Constraints
import androidx.compose.ui.unit.TextUnit
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.repeatOnLifecycle
import java.time.LocalTime
import kotlin.math.PI
import kotlin.math.max
import kotlin.math.sin
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull
import uniffi.tonearm_android.HomeDay
import uniffi.tonearm_android.Tonearm as Core

/** How often the clock is looked at. */
private const val LOOK_MS = 30_000L
/** The height of the sky over the shortcuts. */
private val HELLO = 153.dp
/** How long one sky takes to become the next, as the desktop's `CHANGE`. */
private const val CHANGE_MS = 2400

/**
 * The sky behind Home's top, the desktop's (src/home_sky.rs): a photograph
 * for the time of day, with the moon crossing it at night, behind a treeline
 * in the page's own colour. Kept for as long as the app runs, so Home coming
 * back on screen has it at once.
 */
private object HomeSky {
    var day by mutableStateOf<HomeDay?>(null)
    /** Someone else to greet ([greetForTesting]). */
    var testName: String? = null
    /** The greeting up, and the one on its way in over it. Kept here, not by
     *  the page: Home made again meanwhile goes on where it was. */
    var greeted by mutableStateOf("")
    var turn by mutableStateOf<HelloTurn?>(null)
    /** The picture up, and the one taking over from it, [at] of the way. */
    var up by mutableStateOf<ImageBitmap?>(null)
    var next by mutableStateOf<ImageBitmap?>(null)
    var at by mutableFloatStateOf(0f)
    /** The next one is a daylight sky, which rises. */
    var rising by mutableStateOf(true)
    /** Which sky is up, or on its way in. */
    private var name = ""
    var shown by mutableFloatStateOf(0f)
    var moon by mutableFloatStateOf(0f)
    var moonlight by mutableFloatStateOf(0f)
    var trees: ImageBitmap? = null
    var moonPicture: ImageBitmap? = null
    /** Where the treeline ends and the plain page begins, down from the
     *  page's top: a little under where the shortcuts start. */
    var foot by mutableStateOf(190.dp)

    private fun read(context: Context, file: String): ImageBitmap {
        val options = BitmapFactory.Options().apply { inPreferredConfig = android.graphics.Bitmap.Config.HARDWARE }
        return context.assets.open(file).use { BitmapFactory.decodeStream(it, null, options)!! }.asImageBitmap()
    }

    suspend fun show(context: Context, day: HomeDay) {
        day.moon?.let { moon = it }
        if (day.sky == name) {
            // Left part way in, by Home going off screen.
            if (shown < 1f) animate(shown, 1f, animationSpec = tween(500)) { v, _ -> shown = v }
            return
        }
        val picture = withContext(Dispatchers.IO) {
            if (trees == null) trees = read(context, "trees.webp")
            if (moonPicture == null) moonPicture = read(context, "moon.webp")
            read(context, day.sky)
        }
        val night = day.moon != null
        val wasNight = moonlight > 0f
        name = day.sky
        if (up == null) {
            up = picture
            moonlight = if (night) 1f else 0f
            animate(0f, 1f, animationSpec = tween(500)) { v, _ -> shown = v }
            return
        }
        try {
            at = 0f
            rising = !night
            next = picture
            animate(0f, 1f, animationSpec = tween(CHANGE_MS, easing = LinearEasing)) { v, _ ->
                at = v
                // The moon goes before the daylight reaches it, and comes
                // once it is dark.
                moonlight = (if (wasNight) 1f - v * 2.2f else if (night) v * 2f - 1f else 0f).coerceIn(0f, 1f)
            }
        } finally {
            up = picture
            next = null
            moonlight = if (night) 1f else 0f
        }
    }
}

/** Home coming in as Tonearm opens, the desktop's `Opening`: once, with the
 *  sky, and over at once with a touch or Home going. */
private object Opening {
    /** The milliseconds since it began. */
    var now by mutableFloatStateOf(0f)
    var over by mutableStateOf(false)
}

/** Whether this is Home, whose parts take their turn ([comesIn]). */
private val LocalOpens = staticCompositionLocalOf { false }

/** Home, coming in once as Tonearm opens. */
@Composable
fun HomeOpens(home: @Composable () -> Unit) {
    LaunchedEffect(Unit) {
        if (Opening.over) return@LaunchedEffect
        try {
            val opens = uniffi.tonearm_android.homeOpens()
            withTimeoutOrNull(opens.patience.toLong()) { snapshotFlow { HomeSky.up != null }.first { it } } ?: return@LaunchedEffect
            val whole = opens.whole.toInt()
            animate(0f, whole.toFloat(), animationSpec = tween(whole, easing = LinearEasing)) { v, _ -> Opening.now = v }
        } finally {
            Opening.over = true
        }
    }
    val touched = Modifier.pointerInput(Unit) {
        awaitPointerEventScope {
            awaitFirstDown(requireUnconsumed = false, pass = PointerEventPass.Initial)
            Opening.over = true
        }
    }
    CompositionLocalProvider(LocalOpens provides true) { Box(touched.fillMaxSize()) { home() } }
}

/** On Home as it comes in, fades this in at its turn, by where it is in the
 *  window (the core's `opening`). Everything a page is made of has it: cards,
 *  chips, rows and headings. */
@Composable
fun Modifier.comesIn(): Modifier {
    if (!LocalOpens.current || Snapshot.withoutReadObservation { Opening.over }) return this
    // The last to come, until it is placed.
    val place = remember { floatArrayOf(1f, 1f) }
    return onGloballyPositioned {
        val at = it.positionInWindow()
        val window = it.findRootCoordinates().size
        place[0] = at.x / window.width
        place[1] = at.y / window.height
    }.graphicsLayer { alpha = if (Opening.over) 1f else uniffi.tonearm_android.homeCome(Opening.now, place[0], place[1]) }
}

/** Greets someone else until the app restarts, to see a long name:
 *  `am start -n app.tonearm/.MainActivity --es greet_name Name`. */
fun greetForTesting(name: String) {
    HomeSky.testName = name
}

/** Looks at the clock while Home is on screen, for its sky and greeting. */
@Composable
fun HomeSkyClock(core: Core) {
    val context = LocalContext.current.applicationContext
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    val you = rememberYou(core, rememberFriends(core))
    LaunchedEffect(you) {
        val name = when (you) {
            is AccountState.SignedIn -> you.account.name
            is AccountState.SignedOut -> ""
            else -> null
        }
        lifecycle.repeatOnLifecycle(Lifecycle.State.STARTED) {
            while (true) {
                val hour = LocalTime.now().toSecondOfDay() / 3600f
                val day = withContext(Dispatchers.IO) { uniffi.tonearm_android.homeDay(hour, HomeSky.testName ?: name) }
                HomeSky.day = day
                HomeSky.show(context, day)
                delay(LOOK_MS)
            }
        }
    }
}

/**
 * The sky on Home's panel, down to its foot. As the page scrolls it follows
 * at half its speed, being far away, so it sinks behind the trees, and its
 * light goes.
 */
@Composable
fun HomeSkyView(scrolled: () -> Float) {
    Box(Modifier.fillMaxSize().graphicsLayer { alpha = HomeSky.shown }) {
        Canvas(Modifier.fillMaxSize()) { HomeSky.up?.let { sky(it, scrolled()) } }
        // The next sky comes in from one end: daylight rises from the
        // horizon, and night comes down from the top.
        val next = HomeSky.next
        if (next != null) Canvas(Modifier.fillMaxSize().graphicsLayer { compositingStrategy = CompositingStrategy.Offscreen }) {
            sky(next, scrolled())
            val stops = Array(17) { i ->
                val down = i / 16f
                down to Color.Black.copy(alpha = share(HomeSky.at, if (HomeSky.rising) 1f - down else down))
            }
            drawRect(Brush.verticalGradient(*stops, startY = 0f, endY = HomeSky.foot.toPx()), blendMode = BlendMode.DstIn)
        }
        Canvas(Modifier.fillMaxSize()) { over(scrolled()) }
    }
    if (Season.christmas) {
        Box(
            Modifier.fillMaxWidth().graphicsLayer {
                val gone = scrolled()
                alpha = if (gone.isFinite()) 1f else 0f
                translationY = if (gone.isFinite()) -gone else 0f
            },
        ) {
            Snowfall(Modifier.fillMaxWidth().height(HomeSky.foot))
            FairyLights()
        }
    }
}

/** How far a place is into the change, [reach] (0 to 1) from where it
 *  starts: the desktop's `share`. */
private fun share(at: Float, reach: Float): Float {
    val t = (at * 1.55f - reach * 0.55f).coerceIn(0f, 1f)
    return t * t * t * (t * (t * 6f - 15f) + 10f)
}

/** The light left with the page scrolled: gone before the last of the sky. */
private fun DrawScope.light(scrolled: Float): Float {
    val t = (scrolled / (HomeSky.foot.toPx() * 0.85f)).coerceIn(0f, 1f)
    return 1f - t * t * (3f - 2f * t)
}

private fun DrawScope.picture(picture: ImageBitmap, x: Float, y: Float, scale: Float, alpha: Float = 1f, tint: ColorFilter? = null) =
    withTransform({
        translate(x, y)
        scale(scale, scale, Offset.Zero)
    }) { drawImage(picture, alpha = alpha, colorFilter = tint) }

private fun DrawScope.sky(picture: ImageBitmap, scrolled: Float) {
    val foot = HomeSky.foot.toPx()
    if (scrolled >= foot) return
    val scale = max(size.width / picture.width, foot * 1.05f / picture.height)
    val light = light(scrolled)
    clipRect(bottom = foot - scrolled) {
        picture(picture, (size.width - picture.width * scale) / 2f, foot - picture.height * scale - scrolled / 2f, scale, light)
        // White words are read over it, the brightest afternoon too.
        drawRect(
            Brush.verticalGradient(
                0f to Color.Black.copy(alpha = 0.3f), 0.45f to Color.Black.copy(alpha = 0.1f), 1f to Color.Black.copy(alpha = 0.25f),
                startY = -scrolled, endY = foot - scrolled,
            ),
            alpha = light,
        )
    }
}

private val pageTint = ColorFilter.tint(Tonearm.bg)

/** What is over every sky: the moon, then the trees. */
private fun DrawScope.over(scrolled: Float) {
    val foot = HomeSky.foot.toPx()
    if (scrolled >= foot + 12.dp.toPx()) return
    val moonlight = HomeSky.moonlight * light(scrolled)
    HomeSky.moonPicture?.takeIf { moonlight > 0f }?.let {
        val side = 64.dp.toPx()
        val x = size.width * (0.56f + 0.26f * HomeSky.moon)
        val y = (30f - 14f * sin(HomeSky.moon * PI).toFloat()).dp.toPx()
        clipRect(bottom = foot - scrolled) { picture(it, x, y - scrolled / 2f, side / it.width, moonlight) }
    }
    HomeSky.trees?.let {
        // Solid from six sevenths down, which is where the page begins, so
        // always in the page's colour, whatever the picture's own.
        val scale = max(size.width, 720.dp.toPx()) / it.width
        picture(it, (size.width - it.width * scale) / 2f, foot - it.height * scale * 6f / 7f - scrolled, scale, tint = pageTint)
    }
}

/** Home's top over the sky: the greeting, in the middle of it. */
@Composable
fun HomeHello() {
    val density = LocalDensity.current
    Box(
        Modifier.fillMaxWidth().heightIn(min = HELLO)
            .onSizeChanged { HomeSky.foot = with(density) { it.height.toDp() } + 10.dp }
            .padding(horizontal = 16.dp, vertical = 16.dp),
        contentAlignment = Alignment.Center,
    ) {
        BoxWithConstraints(Modifier.fillMaxWidth(), contentAlignment = Alignment.Center) { HomeSky.day?.let { Hello(it, constraints.maxWidth) } }
    }
}

/** The greeting, in one line [room] wide, smaller where the longest of the
 *  day has no room, and without a name too long for that. It comes in, and turns into the
 *  next, as the core says (its `hello`). */
@Composable
private fun Hello(day: HomeDay, room: Int) {
    val measurer = rememberTextMeasurer(cacheSize = 0)
    val density = LocalDensity.current
    val style = LocalTextStyle.current.merge(
        TextStyle(color = Color.White, fontFamily = Tonearm.font, fontWeight = FontWeight.ExtraBold, textAlign = TextAlign.Center),
    )
    val (named, fit) = remember(day.longest, room, density) {
        // A hair less: letters don't shrink quite as their size does.
        fun fits(text: String) =
            room * 0.98f / max(1, measurer.measure(text, style.copy(fontSize = 29.sp), softWrap = false, maxLines = 1).size.width)
        val named = fits(day.longest) >= LEAST
        named to (if (named) fits(day.longest) else fits(day.plainLongest)).coerceIn(LEAST, 1f)
    }
    val says = if (named) day.greeting else day.plain
    val size = 29.sp * fit
    val sized = style.copy(fontSize = size, lineHeight = size * 1.25f)
    fun laid(text: String) =
        measurer.measure(text, sized, TextOverflow.Ellipsis, maxLines = 1, constraints = Constraints(minWidth = room, maxWidth = room))
    LaunchedEffect(says, sized, room) {
        val going = HomeSky.turn
        if (going != null && going.says != says) {
            HomeSky.greeted = going.says
            HomeSky.turn = null
        }
        if (says.isEmpty() || says == HomeSky.greeted) return@LaunchedEffect
        val turn = going?.takeIf { it.says == says && it.size == size && it.room == room } ?: run {
            val before = HomeSky.greeted.takeIf { it.isNotEmpty() }?.let { laid(it) }
            val next = laid(says)
            withContext(Dispatchers.Default) {
                val look = uniffi.tonearm_android.helloLook(with(density) { size.toPx() })
                HelloTurn(says, size, room, look.time.toInt(), HelloDrawn(before?.let { HelloWords(it, look.blurs) }, HelloWords(next, look.blurs)))
            }
        }
        HomeSky.turn = turn
        val gone = turn.gone()
        animate(gone, 1f, animationSpec = tween((turn.time * (1f - gone)).toInt(), easing = LinearEasing)) { v, _ -> turn.at = v }
        HomeSky.greeted = says
        HomeSky.turn = null
    }
    val turn = HomeSky.turn
    Box {
        Title(HomeSky.greeted, size = size, color = Color.White, weight = FontWeight.ExtraBold, align = TextAlign.Center,
            modifier = Modifier.fillMaxWidth().graphicsLayer { alpha = if (turn == null) 1f else 0f })
        Canvas(Modifier.matchParentSize()) { turn?.run { drawn.run { draw(at) } } }
    }
}

/** A greeting coming in, [at] of the way, laid out at [size] in [room]. */
private class HelloTurn(val says: String, val size: TextUnit, val room: Int, val time: Int, val drawn: HelloDrawn) {
    private val since = SystemClock.uptimeMillis()
    var at by mutableFloatStateOf(0f)

    fun gone() = ((SystemClock.uptimeMillis() - since) / time.toFloat()).coerceIn(0f, 1f)
}

/** The least of its size the greeting is shown at. */
private const val LEAST = 0.6f
/** Places along the words the blur is worked out at; it is even between. */
private const val PLACES = 48

/** A greeting drawn at each of [blurs], white on clear. */
private class HelloWords(laid: TextLayoutResult, blurs: List<Float>) {
    val left = laid.getLineLeft(0)
    val right = laid.getLineRight(0)
    private val margin = (blurs.last() * 3f).toInt() + 2
    private val x = left.toInt() - margin
    private val pictures: List<BitmapShader>

    init {
        val width = right.toInt() - left.toInt() + 2 * margin + 2
        val height = laid.size.height + 2 * margin
        val sharp = ImageBitmap(width, height)
        val canvas = androidx.compose.ui.graphics.Canvas(sharp)
        canvas.translate(-x.toFloat(), margin.toFloat())
        laid.multiParagraph.paint(canvas, Color.White)
        val white = Paint().apply { color = android.graphics.Color.WHITE }
        pictures = blurs.map { blur ->
            // The filter's radius for a standard deviation, as Skia has it.
            val radius = (blur - 0.5f) / 0.57735f
            val picture = if (radius <= 0f) sharp.asAndroidBitmap() else {
                val offset = IntArray(2)
                val soft = sharp.asAndroidBitmap().extractAlpha(Paint().apply { maskFilter = BlurMaskFilter(radius, BlurMaskFilter.Blur.NORMAL) }, offset)
                Bitmap.createBitmap(width, height, Bitmap.Config.ARGB_8888).also {
                    android.graphics.Canvas(it).drawBitmap(soft, offset[0].toFloat(), offset[1].toFloat(), white)
                }
            }
            // Clear at its edges, so nothing is drawn past them.
            BitmapShader(picture, Shader.TileMode.CLAMP, Shader.TileMode.CLAMP).apply {
                setLocalMatrix(Matrix().apply { setTranslate(x.toFloat(), -margin.toFloat()) })
            }
        }
    }

    /** Each picture as solid along the words as [shares] has it from [from]
     *  on, added together. */
    fun draw(canvas: android.graphics.Canvas, shares: ByteArray, from: Int, start: Float, end: Float) {
        val paint = Paint().apply { xfermode = PorterDuffXfermode(PorterDuff.Mode.ADD) }
        pictures.forEachIndexed { n, picture ->
            val first = from + n * PLACES
            val colors = IntArray(PLACES) { android.graphics.Color.argb(shares[first + it].toInt() and 0xFF, 255, 255, 255) }
            if (colors.all { it ushr 24 == 0 }) return@forEachIndexed
            val along = LinearGradient(start, 0f, end, 0f, colors, null, Shader.TileMode.CLAMP)
            paint.shader = ComposeShader(picture, along, PorterDuff.Mode.DST_IN)
            canvas.drawPaint(paint)
        }
    }
}

/** The greeting before, if there was one, and the one coming in. */
private class HelloDrawn(private val before: HelloWords?, private val next: HelloWords) {
    fun DrawScope.draw(at: Float) {
        val shares = uniffi.tonearm_android.helloShares(at, PLACES.toUInt(), before == null)
        val start = minOf(next.left, before?.left ?: next.left)
        val end = maxOf(next.right, before?.right ?: next.right)
        val canvas = drawContext.canvas.nativeCanvas
        val room = size.height
        val layer = canvas.saveLayer(-room, -room, size.width + room, size.height + room, null)
        before?.draw(canvas, shares, 0, start, end)
        next.draw(canvas, shares, shares.size / 2, start, end)
        canvas.restoreToCount(layer)
    }
}
