package app.tonearm

import androidx.activity.compose.BackHandler
import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.core.CubicBezierEasing
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.tween
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.slideInHorizontally
import androidx.compose.animation.slideOutHorizontally
import androidx.compose.animation.togetherWith
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Text
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.delay
import kotlin.math.abs
import kotlin.math.cos
import kotlin.math.sin
import uniffi.tonearm_android.Tonearm as Core

/**
 * The setup screen (docs/onboarding.md): in place of the whole app while a
 * step is due, so it can't be closed and forgotten. Signed out it starts at
 * Welcome; a lost YouTube Music sign in brings back only its page. Which
 * pages are due comes from the core; this keeps which one shows. [onReady]
 * runs once nothing is left. The same as the Windows build's: the wave over
 * the page, Back at the top, Continue in one place at the bottom.
 */
@Composable
fun OnboardingScreen(core: Core, onReady: () -> Unit) {
    var steps by remember { mutableStateOf(core.onboardingSteps().map { it.toInt() }) }
    var shown by rememberSaveable { mutableIntStateOf(steps.firstOrNull() ?: FINISHED) }
    // All of them, as those done or gone without leave `steps`.
    var count by rememberSaveable { mutableIntStateOf(steps.size) }
    // A sign-in web page over the screen, from its step's button.
    var signingIn by remember { mutableStateOf<Int?>(null) }
    var note by remember { mutableStateOf("") }

    // Signing in, here or on the web page, moves on by itself.
    fun refresh() {
        val due = core.onboardingSteps().map { it.toInt() }
        // The last page stays until Start listening.
        steps = if (due.isEmpty() && shown == FINISHED) listOf(FINISHED) else due
        count = maxOf(count, steps.size)
        if (shown !in steps) shown = steps.firstOrNull { it >= shown } ?: steps.firstOrNull() ?: run { onReady(); return }
    }
    LaunchedEffect(Unit) {
        while (true) {
            delay(1000)
            refresh()
        }
    }

    BackHandler(enabled = signingIn != null) { signingIn = null; refresh() }
    when (signingIn) {
        YOUTUBE -> { YouTubeSignIn(core, { signingIn = null; refresh() }) { note = it }; return }
        SPOTIFY -> { SpotifySignIn(core, { signingIn = null; refresh() }) { note = it }; return }
    }

    val place = steps.indexOf(shown).coerceAtLeast(0)
    val canGoBack = remember(steps, shown) { core.onboardingBefore(shown.toUInt()) != null }
    // What a page said stays with it, however it was left.
    val scroll = rememberScrollState()
    LaunchedEffect(shown) { note = ""; scroll.scrollTo(0) }
    fun back() {
        shown = core.onboardingBack(shown.toUInt())?.toInt() ?: return
        refresh()
    }
    // The second tap of a double tap would answer the next page, which has
    // its button in the same place.
    var left by remember { mutableLongStateOf(0L) }
    fun leaving(): Boolean {
        val now = android.os.SystemClock.uptimeMillis()
        return (now - left > 500).also { if (it) left = now }
    }
    fun next() {
        if (!leaving()) return
        if (shown == SPOTIFY || shown == SETUP) {
            core.onboardingFinish(shown.toUInt())
            Prefs.syncSoon(core, wait = 0)
        }
        if (shown == FINISHED) { onReady(); return }
        shown = steps.getOrNull(place + 1) ?: FINISHED
    }
    // Back goes a page back; on the first it does nothing, as there is no app under it.
    BackHandler(enabled = true) { back() }

    Column(Modifier.fillMaxSize().background(Tonearm.bg).systemBarsPadding().imePadding()) {
        Row(
            Modifier.fillMaxWidth().height(52.dp).padding(start = 8.dp, end = 20.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            // Kept in its place while hidden, so the count never moves.
            Box(
                Modifier.size(44.dp).clip(Tonearm.iconShape)
                    .then(if (canGoBack) Modifier.clickable { back() } else Modifier),
                contentAlignment = Alignment.Center,
            ) {
                if (canGoBack) Icon(Icons.back, role = IconRole.Nav)
            }
            Spacer(Modifier.weight(1f))
            Text(
                "${count - steps.size + place + 1} of $count" + if (shown == SPOTIFY) " • optional" else "",
                color = Tonearm.faint, fontFamily = Tonearm.font, fontWeight = FontWeight.Bold, fontSize = 13.sp,
            )
        }
        Column(
            Modifier.weight(1f).fillMaxWidth().verticalScroll(scroll)
                .padding(horizontal = 20.dp).padding(top = 24.dp, bottom = 16.dp),
        ) {
            SetupWave(shown, Modifier.fillMaxWidth().height(56.dp))
            Spacer(Modifier.height(22.dp))
            // The page's own words and boxes: the old fade out, the new fade
            // in from 12 dp over, the way the step went.
            val px = with(LocalDensity.current) { 12.dp.roundToPx() }
            AnimatedContent(
                shown,
                transitionSpec = {
                    val dir = if (targetState > initialState) 1 else -1
                    (fadeIn(tween(160, delayMillis = 120)) + slideInHorizontally(tween(220, delayMillis = 120)) { dir * px })
                        .togetherWith(fadeOut(tween(120)) + slideOutHorizontally(tween(120)) { -dir * px })
                },
                label = "setup page",
            ) { step ->
                Column(verticalArrangement = Arrangement.spacedBy(16.dp)) {
                    Title(TITLES[step], size = 28.sp, weight = FontWeight.ExtraBold, lines = 3)
                    val here = step == FINISHED && core.tonearmAccount() == null
                    Dim(if (here) FINISHED_HERE else ABOUT[step], 15.sp, lines = 6)
                    if (step <= YOUTUBE) Dim(if (step == YOUTUBE) WITHOUT_YOUTUBE else WITHOUT_ACCOUNT, 13.sp, lines = 6)
                    when (step) {
                        ACCOUNT -> TonearmSignInCards(core, { note = it }) { refresh() }
                        YOUTUBE -> {
                            val theirs = rememberYouTubeNote(core)
                            if (theirs.isNotEmpty()) Title(theirs, size = 15.sp, lines = 3)
                            Row { PillButton("Sign in with Google", primary = true) { signingIn = YOUTUBE } }
                        }
                        SPOTIFY -> if (core.spotifyLinked()) {
                            Title("✓  Spotify added", size = 15.sp)
                        } else {
                            Row { PillButton("Connect Spotify", primary = true) { signingIn = SPOTIFY } }
                        }
                        SETUP -> SetupChoices(core)
                    }
                }
            }
        }
        // Outside what scrolls, so it is seen wherever the page is.
        if (note.isNotEmpty()) {
            Dim(note, 14.sp, lines = 4, modifier = Modifier.padding(start = 20.dp, end = 20.dp, top = 12.dp))
        }
        // The keyboard needs their room, and has the page's own buttons.
        if (WindowInsets.ime.getBottom(LocalDensity.current) > 0) return@Column
        // Always here and in the same place; greyed until a sign in is done,
        // which moves on by itself.
        val waiting = shown == ACCOUNT || shown == YOUTUBE
        val skip = shown == SPOTIFY && !core.spotifyLinked()
        // Over the main button, which keeps its place without it.
        if (shown <= YOUTUBE) {
            PillButton(
                if (shown == YOUTUBE) "Continue without signing in" else "Continue without an account",
                tall = true,
                modifier = Modifier.fillMaxWidth().padding(start = 20.dp, end = 20.dp, top = 12.dp),
            ) { if (leaving()) { core.onboardingWithout(shown.toUInt()); refresh() } }
        }
        PillButton(
            when (shown) { WELCOME -> "Get started"; FINISHED -> "Start listening"; else -> if (skip) "Not now" else "Continue" },
            primary = !skip,
            tall = true,
            enabled = !waiting,
            modifier = Modifier.fillMaxWidth().padding(start = 20.dp, end = 20.dp, top = 12.dp, bottom = 16.dp),
        ) { next() }
    }
}

/**
 * Tonearm's logo, five bars, in the middle of a sound wave as wide as the
 * page, more of it lit at each step. On the mixing step it is two songs,
 * pink into violet; on the last it is whole. Bars change height and colour
 * only when the step does, middle ones first, so nothing draws while the
 * page is read.
 */
@Composable
private fun SetupWave(step: Int, modifier: Modifier) {
    BoxWithConstraints(modifier) {
        // One bar every 13 dp or so, an odd number so the logo sits mid way.
        val count = maxOf(25, (((maxWidth.value + 5f) / 13f / 2f).toInt()) * 2 + 1)
        val mid = count / 2
        val reach = maxOf(2f, REACH[step.coerceIn(0, 5)] * mid)
        val heights = List(count) { i ->
            val d = abs(i - mid)
            val lit = d <= reach
            val target = when {
                d <= 2 -> LOGO[i - mid + 2]
                lit -> 0.22f + 0.78f * abs(sin(i * 1.9f + 0.7f) * cos(i * 0.55f))
                else -> 0.06f
            }
            val colour = when {
                step == SETUP && lit -> if (i > mid) VIOLET else Tonearm.accent
                d <= 2 || (step == FINISHED && lit) -> Tonearm.accent
                lit -> Tonearm.dim
                else -> Color(0x2EFFFFFF)
            }
            val h by animateFloatAsState(target, tween(450, delayMillis = d * 10, easing = EASE), label = "bar")
            val c by animateColorAsState(colour, tween(300), label = "bar colour")
            h to c
        }
        Canvas(Modifier.fillMaxSize()) {
            val bar = 7.dp.toPx()
            val gap = (size.width - bar) / (count - 1)
            heights.forEachIndexed { i, (h, c) ->
                val height = maxOf(4.dp.toPx(), size.height * h)
                drawRoundRect(
                    c,
                    topLeft = Offset(i * gap, (size.height - height) / 2),
                    size = Size(bar, height),
                    cornerRadius = CornerRadius(bar / 2),
                )
            }
        }
    }
}

/** Off, Basic or Automix as three rows with a tick, and the fade length
 *  under Basic (Automix picks its own length from the bars). */
@Composable
private fun SetupChoices(core: Core) {
    val types = remember(Prefs.version) { core.crossfadeTypeChoices() }
    var type by remember(types) { mutableIntStateOf(types.selected.toInt()) }
    var length by remember(Prefs.version, type) { mutableIntStateOf(core.crossfadeChoices().selected.toInt()) }
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        CHOICES.forEachIndexed { i, (title, about) ->
            val on = type == i
            Row(
                Modifier.fillMaxWidth().clip(Tonearm.panelShape).background(Tonearm.island)
                    .border(1.dp, if (on) Tonearm.text else Color(0x1FFFFFFF), Tonearm.panelShape)
                    .clickable {
                        type = i
                        core.setCrossfadeType(i.toUInt())
                        Prefs.syncSoon(core)
                    }
                    .padding(14.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(14.dp),
            ) {
                ChoicePicture(i, Modifier.size(64.dp, 36.dp))
                Column(Modifier.weight(1f)) {
                    FlowRow(itemVerticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                        Title(title, size = 15.sp, weight = FontWeight.Bold)
                        if (i == 2) Text("Recommended", color = Tonearm.accent, fontFamily = Tonearm.font, fontWeight = FontWeight.Bold, fontSize = 11.sp)
                    }
                    Dim(about, 13.sp, lines = 6)
                }
                Box(
                    Modifier.size(22.dp).clip(Tonearm.barShape)
                        .then(if (on) Modifier.background(Tonearm.text) else Modifier.border(1.5.dp, Color(0x40FFFFFF), Tonearm.barShape)),
                    contentAlignment = Alignment.Center,
                ) {
                    // The size of its circle, whatever the text size.
                    if (on) Text("✓", color = Color(0xFF08080A), fontWeight = FontWeight.Bold, fontSize = with(LocalDensity.current) { 12.dp.toSp() })
                }
            }
        }
        AnimatedVisibility(type == 1) {
            Column(Modifier.padding(top = 6.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                Dim("Fade length", 13.sp)
                val lengths = remember { core.crossfadeChoices().names.drop(1) }
                StepSlider(lengths, (length - 1).coerceAtLeast(0)) {
                    length = it + 1
                    core.setCrossfade((it + 1).toUInt())
                    Prefs.syncSoon(core)
                }
            }
        }
    }
}

/** Two songs meeting, pink then violet: a gap for Off, a fade for Basic, a
 *  beat matched overlap for Automix. */
@Composable
private fun ChoicePicture(kind: Int, modifier: Modifier) {
    Canvas(modifier) {
        val unit = size.width / 64f
        for (k in 0 until 11) {
            val h = when (kind) { 2 -> WAVE[k]; 1 -> FADE[k]; else -> if (k == 5) 0f else 1f }
            val colour = when {
                k < 5 -> Tonearm.accent
                k > 5 -> VIOLET
                kind == 2 -> Tonearm.text
                else -> Color.Transparent
            }
            val height = size.height * 0.62f * h
            drawRoundRect(
                colour,
                topLeft = Offset((2f + k * 5.6f) * unit, (size.height - height) / 2),
                size = Size(3.4f * unit, height),
                cornerRadius = CornerRadius(1.7f * unit),
            )
        }
    }
}

// The core's numbers for the pages.
private const val WELCOME = 0
private const val ACCOUNT = 1
private const val YOUTUBE = 2
private const val SPOTIFY = 3
private const val SETUP = 4
private const val FINISHED = 5

private val VIOLET = Color(0xFF8F7DFF)
private val EASE = CubicBezierEasing(0.2f, 0.8f, 0.2f, 1f)

// The logo's bars (assets/logo.svg), and how much of each half is lit by step.
private val LOGO = listOf(0.36f, 0.68f, 1f, 0.68f, 0.36f)
private val REACH = listOf(0f, 0.3f, 0.5f, 0.7f, 1f, 1f)
private val WAVE = listOf(0.23f, 0.63f, 0.72f, 0.57f, 0.81f, 0.27f, 0.38f, 0.64f, 0.51f, 0.96f, 0.35f)
private val FADE = listOf(1f, 1f, 1f, 1f, 0.8f, 0f, 0.6f, 0.8f, 1f, 1f, 1f)

private val CHOICES = listOf(
    "Off" to "Each song plays to its end, then the next starts.",
    "Basic" to "The same smooth fade between every song.",
    "Automix" to "Mixes like a DJ: beat matches the next song in on the phrase.",
)

private const val WITHOUT_ACCOUNT = "Without an account everything stays on this phone. Tonearm DJ, Tonearm Connect, friends and starting a Party need one. You can sign in later in Settings."
private const val WITHOUT_YOUTUBE = "Without it you can search, browse and play, though YouTube refuses some songs. Your library, playlists and likes need it. You can sign in later in Settings."
private const val FINISHED_HERE = "Your choices are kept on this phone. Sign in to Tonearm in Settings any time to have them on every device."

private val TITLES = listOf(
    "Welcome to Tonearm",
    "Sign in to Tonearm",
    "Sign in to YouTube Music",
    "Add Spotify",
    "How should songs flow?",
    "You're all set",
)

private val ABOUT = listOf(
    "Your YouTube Music, mixed like a DJ, on every device you own. This takes a couple of minutes.",
    "Your account keeps settings, pins and mixes the same on every device. We email you a six digit code; there's no password.",
    "Tonearm plays your YouTube Music library, playlists and likes. Sign in with your Google account on the next page.",
    "Optional. Your Spotify playlists show in Library and play through Tonearm. You can add it later in Settings.",
    "You can change this any time in Settings › Playback.",
    "Your choices follow you to every device you sign in on.",
)
