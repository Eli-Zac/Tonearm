package app.tonearm

import android.content.Context
import android.graphics.BitmapFactory
import androidx.compose.animation.Crossfade
import androidx.compose.animation.core.LinearEasing
import androidx.compose.animation.core.animate
import androidx.compose.animation.core.tween
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.BlendMode
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.CompositingStrategy
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.drawscope.DrawScope
import androidx.compose.ui.graphics.drawscope.clipRect
import androidx.compose.ui.graphics.drawscope.withTransform
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.text.font.FontWeight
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
import kotlinx.coroutines.withContext
import uniffi.tonearm_android.HomeDay
import uniffi.tonearm_android.Tonearm as Core

/** How often the clock is looked at. */
private const val LOOK_MS = 30_000L
/** How long one sky takes to become the next, as the desktop's `CHANGE`. */
private const val CHANGE_MS = 2400

/**
 * The sky behind Home's top, the desktop's (src/home_sky.rs): a photograph
 * for the time of day, with the moon crossing it at night, behind a treeline
 * in the page's own colour. Kept for as long as the app runs, so Home coming
 * back on screen has it at once.
 */
private object HomeSky {
    var greeting by mutableStateOf("")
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
                val day = withContext(Dispatchers.IO) { uniffi.tonearm_android.homeDay(hour, name) }
                HomeSky.greeting = day.greeting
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

private fun DrawScope.picture(picture: ImageBitmap, x: Float, y: Float, scale: Float, alpha: Float = 1f) =
    withTransform({
        translate(x, y)
        scale(scale, scale, Offset.Zero)
    }) { drawImage(picture, alpha = alpha) }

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
        // Solid from three quarters down, which is where the page begins.
        val scale = max(size.width, 720.dp.toPx()) / it.width
        picture(it, (size.width - it.width * scale) / 2f, foot - it.height * scale * 0.78f - scrolled, scale)
    }
}

/** Home's top over the sky: the greeting, what is playing, and the button
 *  that plays the listener's likes shuffled. */
@Composable
fun HomeHello(now: NowPlaying?, actions: Actions) {
    val density = LocalDensity.current
    Column(
        Modifier.fillMaxWidth()
            .onSizeChanged { HomeSky.foot = with(density) { it.height.toDp() } + 10.dp }
            .padding(start = 16.dp, end = 16.dp, top = 32.dp, bottom = 16.dp),
    ) {
        Crossfade(HomeSky.greeting, animationSpec = tween(600), label = "greeting") {
            Title(it, size = 29.sp, color = Color.White, weight = FontWeight.ExtraBold, modifier = Modifier.fillMaxWidth())
        }
        val title = now?.meta?.title?.toString().orEmpty()
        val line = if (title.isEmpty()) {
            "Search for a song, or pick a mood below"
        } else {
            // Read only while paused: playing, it would be drawn each tick.
            val left = if (now!!.playing || now.duration <= 0) 0L else now.duration - now.position
            listOf(title, now.meta?.artist?.toString().orEmpty(), if (left > 0) "${clock(left)} left" else "")
                .filter { it.isNotEmpty() }.joinToString(" • ")
        }
        Title(line, size = 14.sp, color = Color(0xF2FFFFFF), weight = FontWeight.Medium, modifier = Modifier.padding(top = 3.dp))
        if (actions.signedIn) {
            PillButton(
                "Shuffle your likes", overPicture = true, modifier = Modifier.padding(top = 12.dp),
                icon = { Icon(Icons.shuffle, role = IconRole.Small, tone = IconTone.Strong) },
            ) { actions.shuffleItem(uniffi.tonearm_android.likedSongs()) }
        }
    }
}
