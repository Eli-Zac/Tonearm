package app.tonearm

import android.provider.Settings
import android.view.HapticFeedbackConstants
import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.animate
import androidx.compose.animation.core.CubicBezierEasing
import androidx.compose.animation.core.FastOutSlowInEasing
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.LinearEasing
import androidx.compose.animation.core.tween
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.runtime.withFrameNanos
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.BlendMode
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Paint
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.PathMeasure
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.drawscope.DrawScope
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.drawscope.drawIntoCanvas
import androidx.compose.ui.graphics.drawscope.rotate
import androidx.compose.ui.graphics.drawscope.translate
import androidx.compose.ui.graphics.drawscope.withTransform
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.material3.Text
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.async
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull
import kotlin.math.PI
import kotlin.math.abs
import kotlin.math.cos
import kotlin.math.exp
import kotlin.math.hypot
import kotlin.math.min
import kotlin.math.sin
import kotlin.random.Random

/*
 * Tonearm Mixes making today's mixes, across Home: a record spinning on a
 * turntable at the right, the official red Tonearm label on it, the arm
 * sitting as a real one does; a playful word typed out and untyped
 * ("Cooking…"), the plain line under it fading in and out ("up today's
 * mixes"), and a bar for each step of the making, filling as it really gets
 * done, the needle moving in across the record to match.
 *
 * Easter eggs: now and then the DJ has a booth mishap and sorts it out with
 * a wink, the record and arm acting it out (the mixes carry on underneath).
 * Tapping the card bumps the turntable, with a thump you can feel; keep
 * poking and the DJ notices. Nothing on the card opens anything.
 */

/** The deck, in its own 112 x 112 units, in a real turntable's proportions:
 *  the pivot above and right of the spindle, the arm 7% longer than the
 *  distance between them, so the needle meets the first groove at about
 *  four o'clock and ends by the label. */
private val CENTRE = Offset(50f, 63f)
private const val RECORD = 38f
private val PIVOT = Offset(95f, 19f)
private const val OUTER = 30f
private const val INNER = 16f
private const val BEND = 24f
private val ARM = hypot(PIVOT.x - CENTRE.x, PIVOT.y - CENTRE.y) * 1.07f - 17.4f + 14f

/** Where the needle is with the arm turned `degrees` from pointing right. */
private fun needle(degrees: Float): Offset {
    val a = degrees * PI.toFloat() / 180f
    val b = BEND * PI.toFloat() / 180f
    val hx = ARM - 14f + 19f * cos(b)
    val hy = 19f * sin(b)
    return Offset(PIVOT.x + hx * cos(a) - hy * sin(a), PIVOT.y + hx * sin(a) + hy * cos(a))
}

/** The arm's turn that puts the needle `r` from the spindle, swung in from
 *  its rest (pointing down): the side of the record nearest the pivot. */
private fun armFor(r: Float): Float {
    var d = 80f
    while (d <= 220f) {
        val t = needle(d)
        if (hypot(t.x - CENTRE.x, t.y - CENTRE.y) <= r) return d
        d += 0.05f
    }
    return 140f
}

private val OUTER_ARM = armFor(OUTER)
private val INNER_ARM = armFor(INNER)

/** A fleck of dust on the record, for the Dusty egg. */
private class Speck(val at: Offset, val size: Float, val delay: Float, val drift: Offset)

/** A crumb falling from the donut, for the Snack break egg. */
private class Crumb(val at: Offset, val size: Float, val drift: Offset, val born: Long)

/** Everything the deck draws that moves, read each frame. */
private class Deck {
    var spin by mutableFloatStateOf(0f)
    var speed = 1f
    var speedGoal = 1f
    var kick by mutableFloatStateOf(0f)
    var kickGoal = 0f
    var across by mutableFloatStateOf(0f)
    var wobble by mutableFloatStateOf(0f)
    var specks by mutableStateOf<List<Speck>>(emptyList())
    var dustIn by mutableFloatStateOf(0f)
    var dustOff by mutableFloatStateOf(0f)
    var donut by mutableFloatStateOf(0f)
    var bites by mutableStateOf(0)
    var crumbs by mutableStateOf<List<Crumb>>(emptyList())
    var now by mutableLongStateOf(0L)
}

/** An egg: what it says, then how it's sorted, and its act on the deck. */
private class Egg(val name: String, val lines: List<Pair<Pair<String, String>, Pair<String, String>>>)

private val BACKWARDS = Egg("backwards", listOf(("Hold up…" to "this one's playing backwards") to ("That's better…" to "right way round now")))
private val TOO_FAST = Egg("fast", listOf(("Wheee…" to "someone bumped the speed") to ("Phew…" to "back to normal speed")))
private val DUSTY = Egg("dusty", listOf(("Achoo…" to "this record's a bit dusty") to ("Squeaky clean…" to "back to it")))
private val SNACK = Egg("snack", listOf(("Hang on…" to "the DJ's grabbing a snack") to ("Back…" to "crumbs and all")))
private val BUMPED = Egg("bumped", emptyList())
private val CHANCE_EGGS = listOf(BACKWARDS, TOO_FAST, DUSTY, SNACK)

/** What the DJ says to a tap: the first poke's, then fussier. Past the
 *  last kind it keeps to that one. Never the reaction just shown. */
private val POKES = listOf(
    listOf(
        ("Oops…" to "bumped the turntable") to ("Smooth…" to "nobody saw that"),
        ("Whoa…" to "who knocked the table?") to ("Sorted…" to "still in the groove"),
        ("Eek…" to "the needle jumped") to ("Caught it…" to "right back on"),
    ),
    listOf(
        ("Hey…" to "hands off the decks") to ("Fine…" to "back to it"),
        ("Psst…" to "the DJ's working here") to ("Alright…" to "carrying on"),
        ("Careful…" to "that's a rare one") to ("Phew…" to "not a scratch"),
    ),
    listOf(
        ("Okay okay…" to "the DJ's trying here") to ("Still going…" to "nearly there"),
        ("Seriously…" to "you're up to something") to ("Unbothered…" to "still mixing"),
        ("Ahem…" to "requests go in the queue") to ("Noted…" to "back to the decks"),
        ("Really…" to "again?") to ("Very funny…" to "on with the show"),
    ),
)

/** A line's chance of being followed by an egg once the cooldown is over,
 *  the lines that must come between two, and the most a making shows by
 *  chance. Taps are the user's own and always answered. */
private const val EGG_CHANCE = 0.06f
private const val COOLDOWN = 5
private const val CHANCE_MOST = 1

/** An egg's first line stays up at least this long, so it can be read. */
private const val OOPS_HOLD = 2600L

/** The four steps the bars show, each a part or two of the making as the
 *  core reports it (your music; radios, then checking new artists;
 *  mixing; covers), and how long each usually takes, in seconds, so the
 *  needle crosses the record by how much of the work is done. */
private val STEP_NAMES = listOf("Your music", "New songs", "Mixing", "Covers")
private val STEP_OF_PART = intArrayOf(0, 1, 1, 2, 3)
private val STEP_SECONDS = floatArrayOf(5f, 25f, 2f, 8f)

/** The card's state, kept for the making rather than for the card: scrolled
 *  out of view and back, it carries on with the line it was on. */
private object DjCard {
    val deck = Deck()
    var progress by mutableStateOf<uniffi.tonearm_android.DjProgress?>(null)
    var word by mutableStateOf("")
    var line by mutableStateOf("")
    var lineAlpha by mutableFloatStateOf(0f)
    /** When the part, and the count within it, last changed (nanoTime). */
    var partAt = System.nanoTime()
    var doneAt = System.nanoTime()
    var lastLine: uniffi.tonearm_android.DjLine? = null
    var since = 0
    var lucky = 0
    var lastEgg: Egg? = null
    var pokes = 0
    var lastPoke = 0L
    var lastReaction: Any? = null
    var playing by mutableStateOf(false)
    var queued: Pair<Egg, Pair<Pair<String, String>, Pair<String, String>>>? = null
    /** Made: the bars fill, the needle reaches the label, it says so. */
    var finished by mutableStateOf(false)
    /** Made and seen: the card is a strip counting down to the next mixes. */
    var small by mutableStateOf(false)
}

/** Today's mixes are made: the card finishes before it fades for them. */
fun djCardFinish() {
    DjCard.finished = true
}

/** A making begins: the card starts afresh. */
fun djCardReset() {
    DjCard.finished = false
    DjCard.small = false
    DjCard.progress = null
    DjCard.word = ""
    DjCard.line = ""
    DjCard.lineAlpha = 0f
    DjCard.lastLine = null
    DjCard.since = 0
    DjCard.lucky = 0
}

/** Waits, up to `ms`, for the card to shrink itself once "All done" has
 *  been read. */
suspend fun djCardAwaitShrunk(ms: Long) {
    withTimeoutOrNull(ms) { androidx.compose.runtime.snapshotFlow { DjCard.small }.first { it } }
}

/** "All done" has been seen: the card shrinks where it is to the strip. */
fun djCardShrink() {
    DjCard.small = true
    DjCard.deck.speedGoal = 0.3f
}

/** How full the step's bar is, 0 to 1, from what the core reports: a part
 *  that counts fills a share per one done, creeping a little into the
 *  next; one that doesn't fills towards nine tenths while under way. The
 *  "New songs" step is two parts, half the bar each. */
private fun stepFill(p: uniffi.tonearm_android.DjProgress, now: Long): Float {
    val part = p.part.toInt()
    val step = STEP_OF_PART.getOrElse(part) { 3 }
    val parts = STEP_OF_PART.count { it == step }
    val first = STEP_OF_PART.indexOfFirst { it == step }
    val of = p.of.toInt()
    val within = if (of > 0) {
        val creep = 0.6f * (1f - exp(-(now - DjCard.doneAt) / 1e9f / 1.5f))
        ((p.done.toInt() + if (p.done.toInt() < of) creep else 0f) / of).coerceIn(0f, 1f)
    } else {
        0.9f * (1f - exp(-(now - DjCard.partAt) / 1e9f / 2.5f))
    }
    return ((part - first) + within) / parts
}

@Composable
fun DjMakingCard(@Suppress("UNUSED_PARAMETER") first: String, strip: Boolean = false) {
    val view = LocalView.current
    val context = LocalContext.current
    val still = remember {
        runCatching { Settings.Global.getFloat(context.contentResolver, Settings.Global.ANIMATOR_DURATION_SCALE, 1f) == 0f }.getOrDefault(false)
    }
    val card = DjCard
    val deck = card.deck
    val shake = remember { Animatable(0f) }
    // Taps, and the making moving on to another part: the words change now.
    val wake = remember { Channel<Unit>(Channel.CONFLATED) }

    // Nothing being made: the strip from the start, nothing to finish.
    remember(strip) {
        if (strip && !card.small) {
            card.finished = true
            card.small = true
            deck.across = -0.55f
            deck.speed = 0.3f
        }
        0
    }
    // Back in view: an egg cut short leaves the deck as it should be.
    remember {
        deck.speedGoal = if (card.small) 0.3f else 1f; deck.kickGoal = 0f
        deck.specks = emptyList(); deck.dustIn = 0f; deck.dustOff = 0f
        deck.donut = 0f; deck.bites = 0; deck.crumbs = emptyList()
        card.playing = false; card.queued = null
        if (card.word.isNotEmpty()) card.lineAlpha = 1f
        0
    }

    // How the making is going, from Tonearm Mixes.
    LaunchedEffect(Unit) {
        while (true) {
            val next = withContext(Dispatchers.IO) { runCatching { uniffi.tonearm_android.djProgress() }.getOrNull() }
            val was = card.progress
            if (next != null) {
                if (was == null || next.part != was.part) {
                    card.partAt = System.nanoTime(); card.doneAt = card.partAt
                } else if (next.done != was.done) {
                    card.doneAt = System.nanoTime()
                }
                card.progress = next
            }
            delay(500)
        }
    }

    // The deck, each frame: the record turns at its speed, the arm eases
    // to how much is done, plus any nudge an egg gives it. Now playing
    // covers the card, which would redraw the whole screen for no one.
    val covered = VideoScreen.open
    LaunchedEffect(covered) {
        if (covered) return@LaunchedEffect
        var last = 0L
        while (true) {
            withFrameNanos { now ->
                val dt = if (last == 0L) 0f else min(0.05f, (now - last) / 1e9f)
                last = now
                deck.now = now
                deck.speed += (deck.speedGoal - deck.speed) * min(1f, dt * 4f)
                deck.kick += (deck.kickGoal - deck.kick) * min(1f, dt * 14f)
                if (!still) deck.spin = (deck.spin + dt * deck.speed * 200f + 360f) % 360f
                val p = card.progress
                // Shrunk to the strip, the arm is back at its rest.
                val goal = if (card.small) -0.55f else if (card.finished) 1f else if (p == null) 0.04f else {
                    val step = STEP_OF_PART.getOrElse(p.part.toInt()) { 3 }
                    val before = (0 until step).sumOf { STEP_SECONDS[it].toDouble() }.toFloat()
                    0.04f + 0.96f * (before + stepFill(p, now) * STEP_SECONDS[step]) / STEP_SECONDS.sum()
                }
                deck.across += (goal - deck.across) * min(1f, dt * 2.4f)
                deck.wobble = if (still) 0f else sin(now / 1e9f * 7f) * 0.12f * abs(deck.speed)
            }
        }
    }

    // The words: untype the last, type the next; the line under fades.
    suspend fun change(next: Pair<String, String>, first: Boolean = false) {
        if (!first) {
            coroutineScope {
                val fade = async { animate(card.lineAlpha, 0f, animationSpec = tween(280)) { v, _ -> card.lineAlpha = v } }
                while (card.word.isNotEmpty()) { card.word = card.word.dropLast(1); delay(28) }
                fade.await()
            }
            delay(160)
        }
        card.line = next.second
        for (i in 1..next.first.length) { card.word = next.first.take(i); delay(55) }
        animate(card.lineAlpha, 1f, animationSpec = tween(280)) { v, _ -> card.lineAlpha = v }
    }

    suspend fun act(egg: Egg) {
        when (egg) {
            BACKWARDS -> { deck.speedGoal = -1f; delay(2600); deck.speedGoal = 1f }
            TOO_FAST -> { deck.speedGoal = 4f; delay(2600); deck.speedGoal = 1f }
            BUMPED -> coroutineScope {
                // The card jolts, the needle skids out and bounces back, the
                // record wobbles; a thump, and a tick as it settles.
                view.performHapticFeedback(HapticFeedbackConstants.LONG_PRESS)
                launch { shake.snapTo(0f); shake.animateTo(1f, tween(620, easing = LinearEasing)); shake.snapTo(0f) }
                deck.kickGoal = 26f; deck.speedGoal = 0.4f
                delay(260); deck.kickGoal = -5f
                view.performHapticFeedback(HapticFeedbackConstants.CLOCK_TICK)
                delay(240); deck.kickGoal = 6f
                delay(220); deck.kickGoal = 0f; deck.speedGoal = 1f
            }
            DUSTY -> coroutineScope {
                // The arm lifts and the record stops; dust settles on it,
                // then a breath sweeps across and blows it off the edge.
                deck.kickGoal = 16f; deck.speedGoal = 0f
                delay(350)
                deck.specks = List(18) {
                    val r = 19f + Random.nextFloat() * 17f
                    val a = Random.nextFloat() * 2f * PI.toFloat()
                    Speck(
                        Offset(CENTRE.x + r * cos(a), CENTRE.y + r * sin(a)),
                        0.5f + Random.nextFloat() * 0.9f,
                        Random.nextFloat() * 0.5f,
                        Offset(-50f - Random.nextFloat() * 40f, -6f + Random.nextFloat() * 10f),
                    )
                }
                deck.dustOff = 0f
                Animatable(0f).animateTo(1f, tween(950)) { deck.dustIn = value }
                delay(200)
                Animatable(0f).animateTo(1f, tween(1100, easing = LinearEasing)) { deck.dustOff = value }
                deck.specks = emptyList(); deck.dustIn = 0f; deck.dustOff = 0f
                deck.speedGoal = 1f; deck.kickGoal = 0f
            }
            SNACK -> coroutineScope {
                // The record winds down; a donut pops up beside it and goes
                // in three bites, crumbs falling, then the record picks up.
                deck.speedGoal = 0.15f
                deck.bites = 0; deck.crumbs = emptyList()
                Animatable(0f).animateTo(1f, tween(420, easing = FastOutSlowInEasing)) { deck.donut = value }
                delay(380)
                val crumbFrom = listOf(Offset(24f, 82f), Offset(22f, 95f), Offset(9f, 90f))
                for (b in 1..3) {
                    deck.bites = b
                    val from = crumbFrom[b - 1]
                    deck.crumbs = deck.crumbs + List(4) {
                        Crumb(
                            Offset(from.x - 3f + Random.nextFloat() * 4f, from.y),
                            0.6f + Random.nextFloat() * 0.6f,
                            Offset(-4f + Random.nextFloat() * 8f, 10f + Random.nextFloat() * 8f),
                            System.nanoTime(),
                        )
                    }
                    view.performHapticFeedback(HapticFeedbackConstants.CLOCK_TICK)
                    delay(520)
                }
                Animatable(1f).animateTo(0f, tween(250)) { deck.donut = value }
                deck.bites = 0; deck.crumbs = emptyList()
                deck.speedGoal = 1f
            }
        }
    }

    suspend fun playEgg(egg: Egg, lines: Pair<Pair<String, String>, Pair<String, String>>) {
        card.playing = true
        coroutineScope {
            val acting = async { act(egg) }
            change(lines.first)
            acting.await()
            delay(OOPS_HOLD)
        }
        change(lines.second)
        card.playing = false
    }

    // What it says: a line for the part it's on every few seconds, each up
    // its full time, never the one just shown; an egg now and then. Made,
    // "All done" has its time too, then the card shrinks to its strip.
    LaunchedEffect(Unit) {
        val known = HashMap<Int, List<uniffi.tonearm_android.DjLine>>()
        fun linesFor(part: Int) = known.getOrPut(part) {
            runCatching { uniffi.tonearm_android.djLines(part.toUByte()) }.getOrDefault(emptyList())
        }
        fun nextLine(): Pair<String, String> {
            if (card.finished) return noneMade().let { if (it.isEmpty()) "All done…" to "here are today's mixes" else it[0] to it[1] }
            val all = linesFor(card.progress?.part?.toInt() ?: 0)
            val pick = all.filter { it != card.lastLine }.randomOrNull() ?: all.firstOrNull() ?: return "Cooking…" to "up today's mixes"
            card.lastLine = pick
            return pick.word to pick.line
        }
        // Back in view, the line it was on stays up.
        // The strip says nothing of its own.
        if (card.small) return@LaunchedEffect
        if (card.word.isEmpty()) change(nextLine(), first = true)
        while (true) {
            withTimeoutOrNull(3000) { wake.receive() }
            if (card.small) break
            if (card.finished) {
                change(nextLine())
                delay(3000)
                djCardShrink()
                break
            }
            var egg = card.queued
            if (egg == null && card.since >= COOLDOWN && card.lucky < CHANCE_MOST && Random.nextFloat() < EGG_CHANCE) {
                val e = CHANCE_EGGS.filter { it != card.lastEgg }.random()
                egg = e to e.lines.first()
                card.lucky++
            }
            while (egg != null) {
                card.queued = null
                card.lastEgg = egg.first
                playEgg(egg.first, egg.second)
                card.since = 0
                withTimeoutOrNull(3000) { wake.receive() }
                egg = card.queued
            }
            card.since++
            change(nextLine())
        }
    }

    // A tap bumps the turntable; poking again soon after, the DJ notices.
    fun poke() {
        if (card.playing || card.queued != null || card.finished) return
        val now = System.currentTimeMillis()
        card.pokes = if (now - card.lastPoke < 20_000) min(card.pokes + 1, POKES.size - 1) else 0
        card.lastPoke = now
        val reaction = POKES[card.pokes].filter { it != card.lastReaction }.random()
        card.lastReaction = reaction
        card.queued = BUMPED to reaction
        wake.trySend(Unit)
    }

    // Tonearm Radio's glows drift across and back, 9 s each way.
    val drift = remember { Animatable(0f) }
    LaunchedEffect(covered) {
        if (covered || still) return@LaunchedEffect
        while (true) {
            drift.animateTo(1f, tween(9000, easing = FastOutSlowInEasing))
            drift.animateTo(0f, tween(9000, easing = FastOutSlowInEasing))
        }
    }

    // 0 as the card, 1 as the strip.
    val shrink by animateFloatAsState(
        if (card.small) 1f else 0f,
        tween(700, easing = CubicBezierEasing(0.3f, 0.7f, 0.2f, 1f)),
        label = "dj-strip",
    )
    Box(
        Modifier
            .padding(horizontal = 16.dp)
            .fillMaxWidth()
            .height(112.dp - 56.dp * shrink)
            .graphicsLayer {
                // The bump: a jolt side to side with a slight tilt, settling.
                val (x, r) = shakeAt(shake.value)
                translationX = x * density
                rotationZ = r
            }
            .clip(Tonearm.tileShape)
            .pointerInput(Unit) { detectTapGestures(onTap = { poke() }) }
            .drawBehind {
                drawRect(Color(0xFF3D0C1C))
                val a = Offset(size.width * (0.15f + 0.5f * drift.value), size.height * 1.1f)
                drawCircle(Brush.radialGradient(listOf(Color(0x99FF7A4F), Color.Transparent), a, size.width * 0.55f), size.width * 0.55f, a)
                val b = Offset(size.width * (0.95f - 0.45f * drift.value), -size.height * 0.2f)
                drawCircle(Brush.radialGradient(listOf(Color(0x66FFC46B), Color.Transparent), b, size.width * 0.4f), size.width * 0.4f, b)
            },
    ) {
        Column(
            Modifier
                .align(Alignment.TopStart)
                .height(112.dp)
                .padding(start = 18.dp, end = 116.dp)
                .graphicsLayer { alpha = (1f - shrink / 0.4f).coerceIn(0f, 1f) },
            verticalArrangement = Arrangement.Center,
        ) {
            Text(card.word, color = Color.White, fontSize = 23.sp, fontWeight = FontWeight.ExtraBold, maxLines = 1, softWrap = false, overflow = TextOverflow.Clip)
            Text(
                card.line,
                color = Color.White.copy(alpha = 0.7f * card.lineAlpha),
                fontSize = 14.sp,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            Spacer(Modifier.height(10.dp))
            val p = card.progress
            val step = if (card.finished) STEP_NAMES.size else p?.let { STEP_OF_PART.getOrElse(it.part.toInt()) { 3 } } ?: 0
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                // A bar for each step, filling as that step really gets done.
                Canvas(Modifier.width(96.dp).height(4.dp)) {
                    val gap = 4.dp.toPx()
                    val n = STEP_NAMES.size
                    val w = (size.width - gap * (n - 1)) / n
                    val fill = if (p == null) 0f else stepFill(p, deck.now)
                    for (i in 0 until n) {
                        val x = i * (w + gap)
                        val r = CornerRadius(size.height / 2)
                        drawRoundRect(Color.White.copy(alpha = 0.18f), Offset(x, 0f), Size(w, size.height), r)
                        val f = when {
                            i < step -> 1f
                            i == step -> fill
                            else -> 0f
                        }
                        if (f > 0f) drawRoundRect(Color.White, Offset(x, 0f), Size(w * f, size.height), r)
                    }
                }
                // Which step, and for the covers how many are drawn.
                val label = when {
                    card.finished -> "Ready"
                    p != null && step == 3 && p.of.toInt() > 0 -> "Covers ${p.done} of ${p.of}"
                    else -> STEP_NAMES[step]
                }
                Text(label, color = Color.White.copy(alpha = 0.7f), fontSize = 12.sp, fontWeight = FontWeight.Bold, maxLines = 1, softWrap = false)
            }
        }
        if (shrink > 0f) DjStrip(Modifier.align(Alignment.CenterStart).graphicsLayer { alpha = ((shrink - 0.5f) / 0.5f).coerceIn(0f, 1f) })
        // The deck, as tall as the card; in the strip a little bigger than
        // it, the record centred down it and in from the edge, the arm gone.
        Canvas(Modifier.align(Alignment.TopEnd).width(112.dp).fillMaxHeight()) {
            val unit = 1.dp.toPx()
            val s = 1f - 0.4f * shrink
            val x = 112f * unit * (1f - s) - 6f * unit * shrink
            val y = (size.height / 2f - CENTRE.y * s * unit) * shrink
            withTransform({ translate(x, y); scale(s, s, Offset.Zero) }) { drawDeck(deck, arm = 1f - shrink, u = unit) }
        }
    }
}

private fun noneMade(): List<String> = runCatching { uniffi.tonearm_android.djNoneMade() }.getOrDefault(emptyList())

/** The strip the card shrinks to: a countdown to the next mixes, at
 *  midnight UTC, and when that is by the local clock. */
@Composable
private fun DjStrip(modifier: Modifier) {
    // Both only read the clock, so the strip has them from its first frame.
    val start = remember { runCatching { uniffi.tonearm_android.djSecondsToNext().toLong() }.getOrDefault(0L) }
    val none = remember { noneMade() }
    val words = remember { runCatching { uniffi.tonearm_android.djNextInWords() }.getOrDefault("tomorrow") }
    var left by remember { mutableLongStateOf(start) }
    LaunchedEffect(Unit) {
        val until = System.currentTimeMillis() + start * 1000
        while (true) {
            left = maxOf(0L, (until - System.currentTimeMillis()) / 1000)
            delay(250)
        }
    }
    BoxWithConstraints(modifier.padding(start = 18.dp, end = 72.dp)) {
        val clock = "%d:%02d:%02d".format(left / 3600, left / 60 % 60, left % 60)
        // The strip's height is fixed: large text grows only as far as both lines fit.
        val density = LocalDensity.current
        val size = with(density) { minOf(16.dp * minOf(fontScale, 1.2f), maxWidth / 13).toSp() }
        Column {
            Text(none.getOrNull(2) ?: "Fresh mixes in $clock", color = Color.White, fontSize = size, lineHeight = size * 1.25f, fontWeight = FontWeight.ExtraBold, maxLines = 1, softWrap = false)
            Text(none.getOrNull(3) ?: "Come back $words", color = Color.White.copy(alpha = 0.7f), fontSize = size * 0.8f, lineHeight = size, maxLines = 1, overflow = TextOverflow.Ellipsis)
        }
    }
}

/** The bump's jolt at `t` (0 to 1): pixels across and degrees of tilt. */
private fun shakeAt(t: Float): Pair<Float, Float> {
    if (t <= 0f || t >= 1f) return 0f to 0f
    val keys = floatArrayOf(0f, 0.12f, 0.26f, 0.40f, 0.56f, 0.72f, 1f)
    val xs = floatArrayOf(0f, -7f, 6f, -4f, 3f, -1.5f, 0f)
    val rs = floatArrayOf(0f, -1.4f, 1.1f, -0.6f, 0.35f, -0.15f, 0f)
    var i = 0
    while (i < keys.size - 2 && t > keys[i + 1]) i++
    val f = (t - keys[i]) / (keys[i + 1] - keys[i])
    return (xs[i] + (xs[i + 1] - xs[i]) * f) to (rs[i] + (rs[i + 1] - rs[i]) * f)
}

private val LOGO_BARS = floatArrayOf(10.6f, 19.8f, 29.0f, 38.2f, 47.4f)
private val LOGO_HEIGHTS = floatArrayOf(14f, 26f, 38f, 26f, 14f)

private fun DrawScope.drawDeck(deck: Deck, arm: Float = 1f, u: Float = size.minDimension / 112f) {
    fun o(x: Float, y: Float) = Offset(x * u, y * u)
    val c = o(CENTRE.x, CENTRE.y)
    // The platter's rim under the record.
    drawCircle(Color(0x55000000), (RECORD + 3f) * u, c)
    drawCircle(Color(0xFF1B1B20), (RECORD + 1.5f) * u, c)
    rotate(deck.spin, c) {
        drawCircle(Color(0xFF0C0C0F), RECORD * u, c)
        for (r in floatArrayOf(34f, 31f, 28f, 25f, 22f)) {
            drawCircle(Color.White.copy(alpha = 0.07f), r * u, c, style = Stroke(0.8f * u))
        }
        // A highlight on the vinyl, turning with it.
        drawArc(
            Color.White.copy(alpha = 0.11f), 205f, 70f, false,
            topLeft = o(CENTRE.x - 35f, CENTRE.y - 35f), size = Size(70f * u, 70f * u),
            style = Stroke(3.5f * u, cap = StrokeCap.Round),
        )
        // The label: the official Tonearm logo, red with its white bars.
        drawCircle(
            Brush.linearGradient(listOf(Color(0xFFFF4A4A), Color(0xFFD91E2B)), o(CENTRE.x - 14f, CENTRE.y - 14f), o(CENTRE.x + 14f, CENTRE.y + 14f)),
            14f * u, c,
        )
        val k = 18f / 64f
        for (i in LOGO_BARS.indices) {
            val h = LOGO_HEIGHTS[i]
            drawRoundRect(
                Color.White,
                topLeft = o(CENTRE.x - 9f + LOGO_BARS[i] * k, CENTRE.y - 9f + (32f - h / 2f) * k),
                size = Size(6f * k * u, h * k * u),
                cornerRadius = CornerRadius(3f * k * u),
            )
        }
        drawCircle(Color(0xFFD9D9DE), 1.6f * u, c)
    }
    // Dust settling, then blown off the edge from the right.
    for (s in deck.specks) {
        val appear = ((deck.dustIn * 1.5f - s.delay) * 2f).coerceIn(0f, 1f)
        val start = (112f - s.at.x) / 112f * 0.35f
        val blow = ((deck.dustOff - start) / 0.55f).coerceIn(0f, 1f)
        val e = 1f - (1f - blow) * (1f - blow)
        drawCircle(
            Color(0xFFEFE6D8).copy(alpha = 0.9f * appear * (1f - blow)),
            s.size * u,
            o(s.at.x + s.drift.x * e, s.at.y + s.drift.y * e),
        )
    }
    if (deck.dustOff > 0f) {
        for (i in 0..2) {
            val t = ((deck.dustOff - i * 0.06f) / 0.6f).coerceIn(0f, 1f)
            if (t <= 0f || t >= 1f) continue
            val y = 44f + i * 14f
            val path = Path().apply {
                moveTo(112f * u, y * u)
                quadraticTo(86f * u, (y - 7f) * u, 60f * u, (y - 1f) * u)
                quadraticTo(34f * u, (y + 5f) * u, 2f * u, (y - 6f) * u)
            }
            val m = PathMeasure().apply { setPath(path, false) }
            val len = m.length
            val end = len * t
            val seg = Path()
            m.getSegment((end - 34f * u).coerceAtLeast(0f), end, seg, true)
            val alpha = if (t < 0.25f) t / 0.25f * 0.75f else 0.75f * (1f - (t - 0.25f) / 0.75f)
            drawPath(seg, Color.White.copy(alpha = alpha), style = Stroke((2.2f - i * 0.4f) * u, cap = StrokeCap.Round))
        }
    }
    // The arm: its base stays put; the arm turns on it to the needle's place.
    val p = o(PIVOT.x, PIVOT.y)
    if (arm <= 0f) return
    drawIntoCanvas { it.saveLayer(Rect(0f, 0f, 112f * u, 112f * u), Paint().apply { alpha = arm }) }
    drawCircle(Color(0xFF1B1B20), 8.5f * u, p)
    drawCircle(Color.White.copy(alpha = 0.19f), 8.5f * u, p, style = Stroke(1f * u))
    val turn = OUTER_ARM + (INNER_ARM - OUTER_ARM) * deck.across - deck.kick + deck.wobble
    withTransform({ translate(p.x, p.y); rotate(turn, Offset.Zero) }) {
        drawRoundRect(Color(0xFFD9D9DE), o(-17f, -4.5f), Size(9f * u, 9f * u), CornerRadius(2.2f * u))
        drawRoundRect(Color(0xFFECECF0), o(-8f, -1.5f), Size((ARM - 6f) * u, 3f * u), CornerRadius(1.5f * u))
        withTransform({ translate((ARM - 14f) * u, 0f); rotate(BEND, Offset.Zero) }) {
            drawRoundRect(Color(0xFFECECF0), o(-2f, -1.5f), Size(8f * u, 3f * u), CornerRadius(1.5f * u))
            drawRoundRect(Color.White, o(6f, -3.6f), Size(11f * u, 7.2f * u), CornerRadius(1.6f * u))
            drawRoundRect(Color.White.copy(alpha = 0.67f), o(15.5f, -1.6f), Size(4f * u, 1.4f * u), CornerRadius(0.7f * u))
        }
    }
    drawCircle(Color(0xFFECECF0), 3.5f * u, p)
    drawIntoCanvas { it.restore() }
    // The donut, in a layer of its own so its bites cut only the donut.
    if (deck.donut > 0f) {
        val lift = (1f - deck.donut) * 26f
        val bounds = Rect(0f, 70f * u, 30f * u, 112f * u)
        drawIntoCanvas { canvas ->
            canvas.saveLayer(bounds, Paint().apply { alpha = deck.donut })
            translate(0f, lift * u) {
                drawCircle(Color(0xFFD9954F), 12.5f * u, o(14f, 92f))
                val icing = Path().apply {
                    moveTo(3.2f * u, 90.5f * u)
                    arcTo(Rect(o(3f, 79.5f), Size(22f * u, 22f * u)), 180f, 180f, false)
                    lineTo(24.8f * u, 92f * u)
                    quadraticTo(22f * u, 93.5f * u, 21f * u, 92f * u)
                    quadraticTo(18.6f * u, 94.6f * u, 16.8f * u, 92.6f * u)
                    quadraticTo(14.4f * u, 95.4f * u, 12.4f * u, 93f * u)
                    quadraticTo(10f * u, 95.4f * u, 7.8f * u, 93f * u)
                    quadraticTo(5.4f * u, 94.6f * u, 3.2f * u, 90.5f * u)
                    close()
                }
                drawPath(icing, Color(0xFFFF8FB8))
                val sprinkles = listOf(
                    Triple(8f, 84f, 20f), Triple(12f, 82f, -30f), Triple(18f, 84f, 60f),
                    Triple(20f, 89f, -10f), Triple(6f, 89f, 45f), Triple(16f, 87f, 80f),
                )
                val colours = listOf(Color.White, Color(0xFFFFD166), Color(0xFF7BDFF2), Color(0xFFB5E48C))
                sprinkles.forEachIndexed { i, (x, y, r) ->
                    rotate(r, o(x + 1.3f, y + 0.45f)) {
                        drawRoundRect(colours[i % 4], o(x, y), Size(2.6f * u, 0.9f * u), CornerRadius(0.45f * u))
                    }
                }
                // The hole, and the bites taken so far.
                drawCircle(Color.Black, 4.2f * u, o(14f, 92f), blendMode = BlendMode.Clear)
                val bites = listOf(
                    listOf(Triple(25f, 84f, 6.5f), Triple(22f, 79f, 5f)),
                    listOf(Triple(19f, 96f, 7f), Triple(26f, 93f, 6f)),
                    listOf(Triple(8f, 88f, 8f), Triple(10f, 100f, 7f), Triple(3f, 95f, 7f), Triple(14f, 104f, 6f), Triple(17f, 86f, 8f), Triple(14f, 92f, 8f)),
                )
                for (b in 0 until deck.bites) for ((x, y, r) in bites[b]) {
                    drawCircle(Color.Black, r * u, o(x, y), blendMode = BlendMode.Clear)
                }
            }
            canvas.restore()
        }
        for (cr in deck.crumbs) {
            val t = ((deck.now - cr.born) / 6e8f).coerceIn(0f, 1f)
            if (t >= 1f) continue
            val e = t * t
            drawCircle(Color(0xFFD9954F).copy(alpha = 1f - t), cr.size * u, o(cr.at.x + cr.drift.x * e, cr.at.y + cr.drift.y * e))
        }
    }
}
