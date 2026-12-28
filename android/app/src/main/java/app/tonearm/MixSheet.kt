package app.tonearm

import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.FastOutSlowInEasing
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.gestures.waitForUpOrCancellation
import androidx.compose.foundation.interaction.collectIsPressedAsState
import androidx.compose.ui.graphics.drawscope.clipPath
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.animation.core.LinearEasing
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.infiniteRepeatable
import androidx.compose.animation.core.rememberInfiniteTransition
import androidx.compose.animation.core.tween
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.detectHorizontalDragGestures
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.StrokeJoin
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.drawscope.clipRect
import androidx.compose.ui.graphics.drawscope.scale
import androidx.compose.ui.graphics.drawscope.translate
import androidx.compose.ui.graphics.vector.PathParser
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import uniffi.tonearm_android.Item
import uniffi.tonearm_android.MixEditorChoice
import uniffi.tonearm_android.MixEditorData
import uniffi.tonearm_android.MixHistory
import uniffi.tonearm_android.MixSettings
import uniffi.tonearm_android.mixHistoryChanged
import uniffi.tonearm_android.mixHistoryStep
import uniffi.tonearm_android.Tonearm as Core

/**
 * A preview playhead that keeps its own time. `sample` takes the core's
 * position (0 to 1 across the picture, null while the playing song changes
 * over) and leans the clock towards it; `shown` is where to draw it now.
 * Only a big jump, as after a seek, moves it at once.
 */
private class HeadClock {
    private var at = -1f
    private var rate = 0f
    private var stamp = 0L
    private var lastRaw = -1f
    private var lastRawAt = 0L
    private var heardAt = 0L

    fun reset() {
        at = -1f
        rate = 0f
        lastRaw = -1f
    }

    private fun predicted(now: Long) = at + rate * ((now - stamp) / 1e9f)

    fun sample(raw: Float?, now: Long) {
        if (raw == null) return
        heardAt = now
        // The song coming in has not started: the clock runs on alone.
        if (raw.isNaN()) return
        if (at < 0f) {
            at = raw
            stamp = now
        } else {
            val ahead = predicted(now)
            if (kotlin.math.abs(raw - ahead) > 0.12f) {
                at = raw
            } else {
                at = ahead + (raw - ahead) * 0.1f
            }
            stamp = now
        }
        if (lastRaw >= 0f && now > lastRawAt && raw >= lastRaw) {
            val r = (raw - lastRaw) / ((now - lastRawAt) / 1e9f)
            // The rate is a steady thing: a poll or two off doesn't move it.
            rate = if (rate == 0f) r else rate * 0.85f + r * 0.15f
        }
        lastRaw = raw
        lastRawAt = now
    }

    fun shown(now: Long): Float {
        if (at < 0f) return -1f
        // No word for a while: the preview has left the picture.
        if (now - heardAt > 700_000_000L) return -1f
        return predicted(now).coerceIn(0f, 1f)
    }
}

/** Counts saved transitions, so a mixed playlist's rows load again after one. */
object MixSaves {
    var count by androidx.compose.runtime.mutableIntStateOf(0)
    /** Bumped when a sync with the Tonearm account brought transitions or
     *  mix mode from another device: the open playlist reads both again. */
    var synced by androidx.compose.runtime.mutableIntStateOf(0)

    /** After a sync, with the keys it changed. */
    fun afterSync(keys: List<String>) {
        if (keys.any { it.startsWith("transition/") || it.startsWith("mix/") }) {
            synced++
            count++
        }
    }
}

/**
 * The desktop's transition editor, as a bottom sheet on a phone. Its
 * picture and choices are plain data from tonearm-core.
 */
@Composable
fun MixSheet(
    from: Item,
    to: Item,
    core: Core,
    onClose: () -> Unit,
    onError: (String) -> Unit,
) {
    val scope = rememberCoroutineScope()
    val mutex = remember { Mutex() }
    var data by remember(from.videoId, to.videoId) { mutableStateOf<MixEditorData?>(null) }
    var settings by remember(from.videoId, to.videoId) { mutableStateOf<MixSettings?>(null) }
    var previewing by remember(from.videoId, to.videoId) { mutableStateOf(false) }
    var previewAt by remember(from.videoId, to.videoId) { mutableFloatStateOf(-1f) }
    // Asked to preview, the songs still opening.
    var starting by remember(from.videoId, to.videoId) { mutableStateOf(false) }
    // Developers: Save has a menu that verifies the mix for everyone.
    var developer by remember { mutableStateOf(core.mixDeveloperKnown()) }
    // Beatmatching held down: the picture shows the songs' beats.
    var beatsShown by remember { mutableStateOf(false) }
    // A song being dragged: the play button gives way to the beat lines.
    var dragging by remember { mutableStateOf(false) }

    LaunchedEffect(from.videoId, to.videoId) {
        try {
            val initial = withContext(Dispatchers.IO) { core.mixEditor(from, to) }
            settings = initial.settings
            data = initial
        } catch (e: Exception) {
            onError(e.message ?: "Couldn't open the transition")
        }
    }

    // What the Vocals row offers and where the songs sing.
    LaunchedEffect(data != null) {
        if (data == null || !withContext(Dispatchers.IO) { core.mixEditorFindVocals(from, to) }) return@LaunchedEffect
        val current = settings ?: return@LaunchedEffect
        runCatching { withContext(Dispatchers.IO) { core.mixEditorView(from, to, current) } }
            .onSuccess { if (settings == current) data = it }
    }

    var noSound by remember { mutableStateOf(false) }
    // Until both songs are analysed the editor looks again, so the skeleton
    // waveforms give way to the real ones as soon as they are there. A song
    // waiting its turn, or not started yet, counts, not only one being worked
    // on.
    LaunchedEffect(data != null, data?.from?.analysed, data?.to?.analysed) {
        while (data != null && (data?.from?.analysed != true || data?.to?.analysed != true)) {
            delay(750)
            try {
                val current = settings ?: break
                data = withContext(Dispatchers.IO) { core.mixEditorView(from, to, current) }
                noSound = core.mixEditorNoSound(from, to)
            } catch (e: Exception) {
                onError(e.message ?: "Couldn't load song analysis")
                break
            }
        }
    }

    // The playhead runs on its own clock, every frame. The polls below only
    // nudge it, so steps in the reports, and the moment the playing song
    // changes over, never show as jitter.
    val head = remember(from.videoId, to.videoId) { HeadClock() }
    LaunchedEffect(previewing) {
        while (previewing) {
            withFrameNanos { now -> previewAt = head.shown(now) }
        }
    }

    LaunchedEffect(previewing) {
        // The songs take a moment to open: not playing yet is not the end,
        // until it has started once, or 20 s have gone by.
        var waited = 0
        head.reset()
        while (previewing) {
            val state = try {
                withContext(Dispatchers.IO) { core.mixPreviewActive() to core.mixPreviewPosition() }
            } catch (e: Exception) {
                onError(e.message ?: "Couldn't check the preview")
                null
            }
            if (state?.first == true) {
                starting = false
                head.sample(state.second, System.nanoTime())
            } else if (!starting || waited > 20_000) {
                starting = false
                previewing = false
                head.reset()
                previewAt = -1f
            }
            delay(60)
            waited += 60
        }
        previewAt = -1f
    }

    // Leaving the editor ends a preview it played, as on the desktop, and
    // puts the queue back as it was. One already playing when it opened
    // (from a list's play button) plays on.
    var playedHere by remember { mutableStateOf(false) }
    DisposableEffect(Unit) {
        onDispose {
            if (playedHere) Prefs.scope.launch(Dispatchers.IO) { runCatching { core.endMixPreview() } }
        }
    }

    // Leaving with changes not saved asks first, as the desktop does: by the
    // close button or by Back.
    var asking by remember { mutableStateOf(false) }
    fun leave() {
        if (data?.changed == true) asking = true else onClose()
    }
    androidx.activity.compose.BackHandler { leave() }
    if (asking) {
        ConfirmDialog(
            title = "Discard changes?",
            text = "If you go back now, you'll lose your changes.",
            confirm = "Discard",
            cancel = "Keep editing",
            danger = true,
            onDismiss = { asking = false },
            onConfirm = {
                asking = false
                onClose()
            },
        )
    }

    // Undo and redo, the core's as the desktop's. A drag goes in once, when
    // it is let go, so it is one step.
    var history by remember(from.videoId, to.videoId) { mutableStateOf(MixHistory(emptyList(), emptyList())) }

    suspend fun show(next: MixSettings) {
        settings = next
        data = withContext(Dispatchers.IO) { core.mixEditorView(from, to, next) }
        if (previewing) {
            playedHere = true
            withContext(Dispatchers.IO) { core.previewTransition(from, to, next, emptyList()) }
        }
    }

    fun update(change: suspend (MixSettings) -> MixSettings) {
        scope.launch {
            mutex.withLock {
                val old = settings ?: return@withLock
                try {
                    val next = withContext(Dispatchers.IO) { change(old) }
                    if (next != old) history = mixHistoryChanged(history, old)
                    show(next)
                } catch (e: Exception) {
                    onError(e.message ?: "Couldn't update the transition")
                }
            }
        }
    }

    /** Back one step (`back`), or forward one again. */
    fun step(back: Boolean) {
        scope.launch {
            mutex.withLock {
                val current = settings ?: return@withLock
                val step = mixHistoryStep(history, current, back) ?: return@withLock
                history = step.history
                try {
                    show(step.settings)
                } catch (e: Exception) {
                    onError(e.message ?: "Couldn't update the transition")
                }
            }
        }
    }

    // The whole screen, as the user asked: the editor needs the room, and a
    // sheet left the page showing above it.
    Column(
        Modifier
            .fillMaxSize()
            .background(Tonearm.bg)
            // Taps land on the editor, not the page under it.
            .clickable(
                interactionSource = remember { androidx.compose.foundation.interaction.MutableInteractionSource() },
                indication = null,
            ) {}
            .statusBarsPadding()
            .navigationBarsPadding()
            .padding(top = 6.dp),
    ) {
        Column(Modifier.weight(1f).verticalScroll(rememberScrollState()).padding(horizontal = 20.dp)) {
            // Two rows, as the desktop's: the title with the way out, then
            // the editor's tools.
            Row(
                Modifier.fillMaxWidth().height(46.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Title("Edit transition", size = 18.sp, weight = FontWeight.Bold)
                Spacer(Modifier.weight(1f))
                CloseButton(::leave)
            }
            Row(
                Modifier.fillMaxWidth().height(46.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                UndoRedo(history.past.isNotEmpty(), history.undone.isNotEmpty(), ::step)
                // A link to the transition as it is on screen, to send.
                val shareContext = androidx.compose.ui.platform.LocalContext.current.applicationContext
                var sharing by remember { mutableStateOf(false) }
                Box(
                    Modifier.size(36.dp).clip(Tonearm.iconShape).clickable(enabled = !sharing) {
                        val current = settings ?: return@clickable
                        sharing = true
                        scope.launch {
                            try {
                                val link = withContext(Dispatchers.IO) { core.shareEditedTransition(from, to, current) }
                                TransitionShare.send(shareContext, link)
                            } catch (e: Exception) {
                                onError(e.message ?: "Couldn't share the transition")
                            } finally {
                                sharing = false
                            }
                        }
                    },
                    contentAlignment = Alignment.Center,
                ) {
                    Icon(Icons.share, role = IconRole.Control, tone = IconTone.Idle, modifier = Modifier.alpha(if (sharing) 0.35f else 1f))
                }
                Spacer(Modifier.weight(1f))
                // A choice of the Save menu (`SaveAct`: 0 Save, 1 Save and
                // verify, 2 Verify, 3 Remove the verified mix). Save keeps the
                // mix and leaves; Verify and Remove change the library only, so
                // the editor stays open.
                fun save(act: Int) {
                    val current = settings ?: return
                    scope.launch {
                        try {
                            if (act == 2 || act == 3) {
                                withContext(Dispatchers.IO) { core.verifyMix(from, to, act == 2) }
                                MixSaves.count++
                                show(current)
                                return@launch
                            }
                            withContext(Dispatchers.IO) { core.setTransition(from, to, current, act == 1) }
                            if (act == 1) {
                                try {
                                    withContext(Dispatchers.IO) { core.verifyMix(from, to, true) }
                                } catch (e: Exception) {
                                    onError(e.message ?: "Couldn't update the verified mix")
                                }
                            }
                            // The playlist's chips read again, so the saved
                            // transition's name shows on its row.
                            MixSaves.count++
                            // To the Tonearm account, for the other devices.
                            Prefs.syncSoon(core)
                            onClose()
                        } catch (e: Exception) {
                            onError(e.message ?: "Couldn't save the transition")
                        }
                    }
                }
                val menu = data?.saveMenu?.takeIf { developer && it.choices.isNotEmpty() }
                // White when there is something to save or verify, and only
                // then does the menu beside it open, as Save does.
                val lit = data?.changed == true || (menu != null && menu.primary != 0)
                PillButton(menu?.label ?: "Save", primary = lit, enabled = lit) {
                    save(menu?.primary ?: 0)
                }
                if (menu != null) {
                    // The menu opens whenever it has a choice to pick, with
                    // nothing to save too (to remove a verified mix).
                    val usable = menu.choices.any { it.enabled }
                    Box(
                        Modifier.size(48.dp, 36.dp).clip(Tonearm.iconShape)
                            .background(if (lit) Color(0xFFF0F0F3) else if (usable) Color(0x14FFFFFF) else Color(0x0AFFFFFF))
                            .clickable(enabled = usable) {
                                val offered = menu.choices.filter { it.enabled }
                                Choices.open = ChoiceRequest("Save", offered.map { it.title }, -1) { picked -> save(offered[picked].act) }
                            },
                        contentAlignment = Alignment.Center,
                    ) {
                        Icon(Icons.down, role = IconRole.Control, tone = if (lit) IconTone.Dark else IconTone.Idle, modifier = Modifier.alpha(if (usable) 1f else 0.35f))
                    }
                }
            }

            SongLine(
                from, data?.from?.bpm, data?.from?.camelot, data?.from?.keyColor,
                data == null || data?.from?.analyzing == true, data?.whyUnmatched,
            )
            Spacer(Modifier.height(12.dp))

            // Songs not analysed yet have to be fetched first.
            if (!Connection.online && data != null && (data?.from?.analysed != true || data?.to?.analysed != true)) {
                Dim("You're offline. The songs' waveforms show once you're back online.", 13.sp, lines = 2, modifier = Modifier.padding(bottom = 12.dp))
            } else if (data != null && noSound) {
                Dim("Couldn't load one of these songs to analyse it. Trying again in a minute.", 13.sp, lines = 2, modifier = Modifier.padding(bottom = 12.dp))
            }
            val picture = data?.picture
            if (picture == null) {
                Bone(Modifier.fillMaxWidth().aspectRatio(340f / 230f), Tonearm.panelShape)
            } else {
                Box(contentAlignment = Alignment.Center) {
                    MixPictureView(
                        picture = picture,
                        playhead = previewAt,
                        showBeats = beatsShown,
                        onDragging = { dragging = it },
                        outLoading = data?.from?.analysed != true,
                        inLoading = data?.to?.analysed != true,
                        onDrag = { side, delta, exact ->
                            update { current -> core.mixEditorDrag(from, to, current, side.toUInt(), delta, exact) }
                        },
                        onMoveVocals = { side, at -> update { current -> core.mixEditorMoveVocals(current, side.toUInt(), at) } },
                    )
                    // Preview, in the middle of the picture as on the desktop:
                    // play, or stop while it plays, with an outline running
                    // round it while the songs open. It gives way to the beat
                    // lines while a song is dragged or Beatmatching is held.
                    val buttonShown by animateFloatAsState(if (dragging || beatsShown) 0f else 1f, tween(150), label = "preview button")
                    if (buttonShown > 0f) Box(Modifier.graphicsLayer { alpha = buttonShown }) {
                        PreviewButton(
                            previewing, starting,
                            loading = data?.from?.analysed != true || data?.to?.analysed != true,
                        ) {
                            val current = settings ?: return@PreviewButton
                            scope.launch {
                                try {
                                    if (previewing || starting) {
                                        starting = false
                                        withContext(Dispatchers.IO) { core.pause() }
                                        previewing = false
                                    } else {
                                        starting = true
                                        playedHere = true
                                        withContext(Dispatchers.IO) { core.previewTransition(from, to, current, emptyList()) }
                                        previewing = true
                                    }
                                } catch (e: Exception) {
                                    starting = false
                                    onError(e.message ?: "Couldn't preview the transition")
                                }
                            }
                        }
                    }
                    // How many bars, on the card's bottom edge as Spotify's.
                    data?.choices?.firstOrNull()?.let { length ->
                        ChoiceDropdown(
                            length.title, length.options, length.selected.toInt(),
                            { picked -> update { current -> core.mixEditorChoice(from, to, current, 0u, picked.toUInt()) } },
                            Modifier.align(Alignment.BottomCenter).offset(y = 16.dp),
                            least = 0.dp,
                            solid = true,
                        )
                    }
                }
            }

            Spacer(Modifier.height(24.dp))
            SongLine(
                to, data?.to?.bpm, data?.to?.camelot, data?.to?.keyColor,
                data == null || data?.to?.analyzing == true, data?.whyUnmatched,
            )
            Box(Modifier.fillMaxWidth().height(lineHeight(28)), contentAlignment = Alignment.CenterStart) {
                if (!data?.whyUnmatched.isNullOrEmpty()) {
                    Title(data!!.whyUnmatched, size = 11.sp, color = Color(0xFFF5A524), weight = FontWeight.Medium, lines = 2)
                }
            }
            Dim("Presets", 12.sp, modifier = Modifier.fillMaxWidth(), lines = 1)
            Spacer(Modifier.height(6.dp))
            if (data == null) {
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    repeat(4) { Bone(Modifier.width(68.dp).height(36.dp), Tonearm.iconShape) }
                }
            } else {
                Row(
                    Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()),
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    data!!.presets.forEachIndexed { index, name ->
                        val selected = data!!.presetSelected == index
                        Row(
                            Modifier.height(36.dp).clip(Tonearm.iconShape)
                                .background(if (selected) Color(0xFFF0F0F3) else Color(0x14FFFFFF))
                                .clickable {
                                    update { current -> core.mixEditorPreset(from, to, current, index.toUInt()) }
                                }
                                .padding(horizontal = 12.dp),
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            // Auto carries the Mix sliders, as on the desktop.
                            if (index == 0) {
                                Icon(Icons.mix, role = IconRole.Mark, tone = if (selected) IconTone.Dark else IconTone.On)
                                Spacer(Modifier.width(6.dp))
                            }
                            Title(
                                name, size = 14.sp, color = if (selected) Color(0xFF08080A) else Tonearm.text,
                                weight = FontWeight.SemiBold,
                            )
                        }
                    }
                }
            }
            Spacer(Modifier.height(12.dp))
            if (data == null) {
                repeat(9) { Bone(Modifier.fillMaxWidth().height(52.dp), Tonearm.panelShape); Spacer(Modifier.height(8.dp)) }
                Spacer(Modifier.height(6.dp))
            } else {
                data!!.choices.forEachIndexed { index, choice ->
                    // Length is the pill on the picture.
                    if (index == 0) return@forEachIndexed
                    ChoiceRow(choice) { picked ->
                        update { current -> core.mixEditorChoice(from, to, current, index.toUInt(), picked.toUInt()) }
                    }
                    Spacer(Modifier.height(8.dp))
                }
                ToggleRow("Beatmatching", data!!.beatmatch, data!!.canBeatmatch, onHeld = { beatsShown = it }) {
                    update { current -> core.mixEditorBeatmatch(current, data!!.canBeatmatch) }
                }
                Spacer(Modifier.height(8.dp))
                ToggleRow("Key lock", data!!.keyLock, data!!.canBeatmatch && data!!.beatmatch) {
                    update { current -> core.mixEditorKeyLock(current, data!!.canBeatmatch) }
                }
                Spacer(Modifier.height(14.dp))
            }
        }
    }
}

/** The desktop's preview button on the picture: 44 by 32, play or stop. */
@Composable
private fun PreviewButton(previewing: Boolean, starting: Boolean, loading: Boolean = false, onClick: () -> Unit) {
    val spin = rememberInfiniteTransition(label = "spin")
    val turn by spin.animateFloat(0f, 1f, infiniteRepeatable(tween(1100, easing = LinearEasing)), label = "turn")
    Box(Modifier.size(52.dp, 40.dp), contentAlignment = Alignment.Center) {
        // The outline runs while the songs open, and while one is still to be
        // analysed, when there is nothing to preview yet.
        if ((starting || loading) && !previewing) {
            Canvas(Modifier.fillMaxSize()) {
                val stroke = 2.dp.toPx()
                val radius = androidx.compose.ui.geometry.CornerRadius(13.dp.toPx())
                drawRoundRect(Color(0x1FFFFFFF), cornerRadius = radius, style = Stroke(stroke))
                // A bright piece of the outline running round it.
                val path = Path().apply {
                    addRoundRect(androidx.compose.ui.geometry.RoundRect(stroke / 2, stroke / 2, size.width - stroke / 2, size.height - stroke / 2, radius))
                }
                val measure = androidx.compose.ui.graphics.PathMeasure().apply { setPath(path, false) }
                val length = measure.length
                val piece = Path()
                val start = turn * length
                val end = start + length * 0.22f
                measure.getSegment(start, minOf(end, length), piece, true)
                if (end > length) measure.getSegment(0f, end - length, piece, true)
                drawPath(piece, Color.White, style = Stroke(stroke, cap = StrokeCap.Round))
            }
        }
        Box(
            Modifier.size(44.dp, 32.dp).clip(Tonearm.iconShape).background(Color(0x26FFFFFF))
                .clickable(enabled = !loading, onClick = onClick),
            contentAlignment = Alignment.Center,
        ) {
            if (previewing) Box(Modifier.size(11.dp).clip(Tonearm.tagShape).background(Color.White))
            else Icon(Icons.play, role = IconRole.Small, filled = true, tone = IconTone.Strong)
        }
    }
}

@Composable
private fun SongLine(
    item: Item,
    bpm: String?,
    camelot: String?,
    keyColor: UInt?,
    analyzing: Boolean,
    warning: String?,
) {
    Row(Modifier.fillMaxWidth().height(32.dp), verticalAlignment = Alignment.CenterVertically) {
        Art(item.thumb, 32.dp, Tonearm.artShape(32.dp))
        Spacer(Modifier.width(10.dp))
        Title(
            item.title + if (item.artist.isNotEmpty()) "  •  ${item.artist}" else "",
            size = 14.sp, modifier = Modifier.weight(1f).padding(end = 8.dp),
        )
        if (bpm.isNullOrEmpty()) {
            if (analyzing) Bone(Modifier.width(48.dp).height(12.dp)) else Spacer(Modifier.width(48.dp))
        } else {
            Title(
                bpm, size = 13.sp, color = if (!warning.isNullOrEmpty()) Color(0xFFF5A524) else Tonearm.dim,
                weight = if (!warning.isNullOrEmpty()) FontWeight.SemiBold else FontWeight.Normal,
            )
        }
        Spacer(Modifier.width(8.dp))
        if (camelot.isNullOrEmpty()) {
            if (analyzing) Bone(Modifier.width(24.dp).height(14.dp)) else Spacer(Modifier.width(24.dp))
        } else {
            KeyChip(camelot, keyColor ?: 0xFF777777u)
        }
    }
}

@Composable
private fun ChoiceRow(choice: MixEditorChoice, onPick: (Int) -> Unit) {
    Box(Modifier.fillMaxWidth().height(52.dp).clip(Tonearm.panelShape).background(Color(0x0AFFFFFF))) {
        Row(Modifier.fillMaxSize().padding(start = 14.dp), verticalAlignment = Alignment.CenterVertically) {
            Box(Modifier.width(3.dp).height(16.dp).clip(Tonearm.barShape).background(Color(choice.accent.toInt())))
            val live = choice.options.size > 1
            Title(choice.title, size = 15.sp, color = if (live) Tonearm.text else Tonearm.dim, modifier = Modifier.padding(start = 9.dp))
            // Nothing to choose: its one option says why.
            if (!live) {
                Spacer(Modifier.weight(1f))
                Dim(choice.options.first(), 14.sp, modifier = Modifier.padding(end = 16.dp), lines = 1)
            }
        }
        if (choice.options.size <= 1) return@Box
        // Over the whole row, so a tap anywhere on it opens the choices.
        ChoiceDropdown(choice.title, choice.options, choice.selected.toInt(), onPick, Modifier.fillMaxSize(), plain = true)
    }
}

@Composable
private fun ToggleRow(title: String, on: Boolean, enabled: Boolean, onHeld: (Boolean) -> Unit = {}, onToggle: () -> Unit) {
    // Held down, the picture shows what the row is about, as hovering does
    // on the desktop.
    val press = remember { androidx.compose.foundation.interaction.MutableInteractionSource() }
    val held by press.collectIsPressedAsState()
    LaunchedEffect(held) { onHeld(held) }
    Row(
        Modifier.fillMaxWidth().height(52.dp).clip(Tonearm.panelShape)
            .background(Color(0x0AFFFFFF))
            .clickable(interactionSource = press, indication = androidx.compose.foundation.LocalIndication.current, enabled = enabled, onClick = onToggle)
            .padding(horizontal = 16.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Title(title, size = 15.sp, color = if (enabled) Tonearm.text else Tonearm.dim, modifier = Modifier.weight(1f))
        Box(
            Modifier.width(42.dp).height(24.dp).clip(Tonearm.barShape)
                .background(if (on && enabled) Tonearm.accent else Color(0x30FFFFFF)),
            contentAlignment = if (on && enabled) Alignment.CenterEnd else Alignment.CenterStart,
        ) {
            Box(Modifier.padding(horizontal = 3.dp).size(18.dp).clip(CircleShape).background(Color.White))
        }
    }
}

/**
 * A waveform that is still on its way: rounded bars of changing height down
 * the middle of the band from `top` to `bottom`, with a band of light
 * sweeping along them, as the other skeletons do. Drawn in the picture's own
 * 340 by 230 units.
 */
private fun androidx.compose.ui.graphics.drawscope.DrawScope.skeletonWaveform(top: Float, bottom: Float, sweep: Float) {
    val bars = 56
    val step = 340f / bars
    val middle = (top + bottom) / 2f
    for (i in 0 until bars) {
        // Heights that look like a song, the same every time.
        val shape = kotlin.math.abs(kotlin.math.sin(i * 0.55f)) * 0.6f + kotlin.math.abs(kotlin.math.sin(i * 1.7f + 1f)) * 0.4f
        val height = (10f + shape * (bottom - top - 26f)).coerceAtMost(bottom - top - 8f)
        val x = i * step
        // How near this bar is to the light, wrapping round at the end.
        val d = kotlin.math.abs(((x / 340f - sweep + 1.5f) % 1f) - 0.5f)
        val light = (1f - d * 4f).coerceIn(0f, 1f)
        drawRoundRect(
            Color.White.copy(alpha = 0.07f + 0.13f * light),
            topLeft = Offset(x + step * 0.18f, middle - height / 2f),
            size = androidx.compose.ui.geometry.Size(step * 0.64f, height),
            cornerRadius = androidx.compose.ui.geometry.CornerRadius(step * 0.32f),
        )
    }
}

/** As wide as a finger needs, its grip narrower. */
private val VOCALS_HANDLE = 44.dp

/**
 * Where a song's singing stops or starts in the picture: a line down its half
 * with a grip on it, at the bottom for the song coming in.
 */
@Composable
private fun VocalsHandle(incoming: Boolean, tint: Color, modifier: Modifier) {
    Box(modifier, contentAlignment = if (incoming) Alignment.BottomCenter else Alignment.TopCenter) {
        Box(Modifier.width(3.dp).fillMaxHeight().clip(Tonearm.barShape).background(tint))
        Box(Modifier.size(30.dp, 24.dp).clip(Tonearm.iconShape).background(tint), contentAlignment = Alignment.Center) {
            Icon(Icons.lyrics, role = IconRole.Small, tone = IconTone.Dark)
        }
    }
}

/** How far a held arrow moves its song each step, in seconds of the mix. */
private const val FINE_NUDGE_SECONDS = 0.01f

/** How long an arrow is held before it moves 10 ms at a time, then how often. */
private const val FINE_HOLD_MS = 400L
private const val FINE_REPEAT_MS = 90L

@Composable
private fun MixPictureView(
    picture: uniffi.tonearm_android.MixPicture,
    playhead: Float,
    onDrag: (Int, Double, Boolean) -> Unit,
    // Where a song's singing stops or starts, let go somewhere new: its side
    // and 0 to 1 through the mix.
    onMoveVocals: (Int, Double) -> Unit,
    // Shown without a drag too, while the Beatmatching row is held.
    showBeats: Boolean = false,
    // Told when a song starts or stops being dragged.
    onDragging: (Boolean) -> Unit = {},
    // A song with no analysis has no waveform yet: a skeleton of one shows
    // in its half of the picture, shimmering, until the analysis is done.
    outLoading: Boolean = false,
    inLoading: Boolean = false,
) {
    // One sweep of light along the skeleton bars, 1.4 s.
    val shimmer = if (outLoading || inLoading) {
        rememberInfiniteTransition(label = "waveform skeleton")
            .animateFloat(0f, 1f, infiniteRepeatable(tween(1400, easing = LinearEasing)), label = "sweep").value
    } else {
        0f
    }
    var size by remember { mutableStateOf(IntSize.Zero) }
    var dragSide by remember { mutableIntStateOf(-1) }
    // How far the finger has gone, in the picture's 340 units.
    var dragUnits by remember { mutableFloatStateOf(0f) }
    LaunchedEffect(dragSide >= 0) { onDragging(dragSide >= 0) }
    val scaleFactor = size.width.coerceAtLeast(1).toFloat() / 340f
    // A beat across the picture, in its units: a dragged song snaps to the
    // beat lines, as Spotify's, easing there so the eye can follow.
    val step = if (picture.span > 0f) (picture.step / picture.span * 340.0).toFloat() else 0f
    // Beats this many apart are marked, as the grid has them (`grid_every`
    // in Rust): a long mix's thin out to bars and phrases rather than crowd,
    // the green marks on the bars or phrases drawn brighter. Songs snap to
    // the marks shown, but never further than a bar.
    val every = run {
        var e = 1
        while (step > 0f && step * e < 7f && e < 1024) e *= 2
        e
    }
    val major = run {
        var m = 4
        while (m <= every) m *= 4
        m
    }
    val snapStep = step * minOf(every, 4)
    fun snapped(units: Float) = if (snapStep > 0f) kotlin.math.round(units / snapStep) * snapStep else units
    val scope = rememberCoroutineScope()
    val haptics = LocalHapticFeedback.current
    // Let go, a song stays where it was shown until the picture is drawn
    // again with it there, rather than jumping back first. New offsets come
    // with the new picture, in the same frame: reset a frame later, the new
    // picture showed once shifted by the old drag as well.
    // Kept in one holder that the drag handler reads each time, not a value
    // it caught when it started: it starts once, so a caught list went stale
    // after the first redraw, and later drags moved offsets no longer drawn.
    val offsets = remember { object { var picture: uniffi.tonearm_android.MixPicture? = null; var list = listOf(Animatable(0f), Animatable(0f)) } }
    if (offsets.picture != picture) {
        offsets.picture = picture
        offsets.list = listOf(Animatable(0f), Animatable(0f))
    }
    val shown = offsets.list
    // A new length redraws the songs at their new scale: they start at the
    // old one and ease to it about the centre line, the card staying put and
    // its grid fading in.
    val zoom = remember { object { var span = picture.span; var k = 1f; var fresh = false } }
    val settle = remember { Animatable(1f) }
    if (zoom.span != picture.span) {
        val last = zoom.span
        zoom.span = picture.span
        zoom.k = if (last > 0f && picture.span > 0f && dragSide < 0 && kotlin.math.abs(picture.span / last - 1f) > 0.01f) picture.span / last else 1f
        zoom.fresh = zoom.k != 1f
    }
    LaunchedEffect(picture.span) {
        if (zoom.fresh) {
            settle.snapTo(0f)
            zoom.fresh = false
            settle.animateTo(1f, tween(320, easing = FastOutSlowInEasing))
        }
    }
    fun glide(side: Int, to: Float) {
        val target = offsets.list[side]
        scope.launch { target.animateTo(to, tween(160, easing = FastOutSlowInEasing)) }
    }
    // The song whose arrows show: a tap on it, for a few seconds. A beat
    // that way each tap, as Spotify's arrows on hover.
    var arrowsFor by remember { mutableIntStateOf(-1) }
    var arrowsAt by remember { mutableLongStateOf(0L) }
    LaunchedEffect(arrowsFor, arrowsAt) {
        if (arrowsFor >= 0) {
            delay(4000)
            arrowsFor = -1
        }
    }
    // Arrow taps add up, then go in together a moment later.
    var nudged by remember { mutableStateOf(listOf(0f, 0f)) }
    LaunchedEffect(nudged) {
        if (nudged.all { it == 0f }) return@LaunchedEffect
        delay(280)
        val moves = nudged
        nudged = listOf(0f, 0f)
        moves.forEachIndexed { side, units ->
            if (units != 0f) onDrag(side, (-units / 340f * picture.span).toDouble(), false)
        }
    }
    // An arrow held moves its song 10 ms at a time instead, for a mix a
    // hair off the beat: added up and sent the same way, as exact moves.
    var fine by remember { mutableStateOf(listOf(0f, 0f)) }
    LaunchedEffect(fine) {
        if (fine.all { it == 0f }) return@LaunchedEffect
        delay(280)
        val moves = fine
        fine = listOf(0f, 0f)
        moves.forEachIndexed { side, units ->
            if (units != 0f) onDrag(side, (-units / 340f * picture.span).toDouble(), true)
        }
    }
    fun nudge(side: Int, beats: Int) {
        arrowsAt = System.nanoTime()
        nudged = nudged.toMutableList().also { it[side] += beats * step }
        glide(side, nudged[side] + fine[side])
    }
    fun nudgeFine(side: Int, right: Boolean) {
        arrowsAt = System.nanoTime()
        val units = FINE_NUDGE_SECONDS / picture.span * 340f
        fine = fine.toMutableList().also { it[side] += if (right) units else -units }
        glide(side, nudged[side] + fine[side])
    }
    val paths = remember(picture) {
        listOf(
            picture.bars, picture.beats, picture.outWave, picture.outLow, picture.inWave, picture.inLow,
            picture.effect, picture.filter, picture.bass, picture.volume, picture.centre,
            picture.loopFirst, picture.loopRest, picture.outSung, picture.inSung,
        ).map { command -> PathParser().parsePathString(command).toPath() }
    }
    // Where each song's singing is taken out, across the picture; dragged,
    // it is under the finger, on the nearest line a song would snap to.
    var vocalsDragged by remember(picture) { mutableStateOf<Pair<Int, Float>?>(null) }
    fun vocalsAt(side: Int): Float? =
        (if (side == 0) picture.outSungUntil else picture.inSungFrom)?.let { at -> vocalsDragged?.takeIf { it.first == side }?.second ?: at }
    Box {
    Canvas(
        Modifier.fillMaxWidth().aspectRatio(340f / 230f).onSizeChanged { size = it }
            .pointerInput(picture.span) {
                detectTapGestures { point ->
                    arrowsFor = if (point.y < size.height / 2f) 0 else 1
                    arrowsAt = System.nanoTime()
                }
            }
            // Sideways only: a swipe up or down that starts on the picture
            // scrolls the sheet, as anywhere else.
            .pointerInput(picture.span, scaleFactor, step) {
                detectHorizontalDragGestures(
                    onDragStart = { point ->
                        dragSide = if (point.y < size.height / 2f) 0 else 1
                        dragUnits = 0f
                        arrowsFor = -1
                    },
                    onDragEnd = {
                        val side = dragSide
                        val units = snapped(dragUnits)
                        dragSide = -1
                        dragUnits = 0f
                        if (side >= 0 && units != 0f) onDrag(side, (-units / 340f * picture.span).toDouble(), false)
                        else if (side >= 0) glide(side, 0f)
                    },
                    onDragCancel = {
                        if (dragSide >= 0) glide(dragSide, 0f)
                        dragSide = -1
                        dragUnits = 0f
                    },
                    onHorizontalDrag = { change, amount ->
                        change.consume()
                        val before = snapped(dragUnits)
                        dragUnits += amount / scaleFactor
                        val now = snapped(dragUnits)
                        if (now != before && dragSide >= 0) {
                            // A tick for each beat line the song lands on.
                            haptics.performHapticFeedback(HapticFeedbackType.SegmentFrequentTick)
                            glide(dragSide, now)
                        }
                    },
                )
            },
    ) {
        if (size.width <= 0) return@Canvas
        val color = picture.palette
        // Always read, so the canvas draws again as the animation runs, even
        // on the first frame of a new length when it isn't needed yet.
        val progress = settle.value
        val left = if (zoom.fresh) 1f else 1f - progress
        val zoomed = 1f + (zoom.k - 1f) * left
        scale(scaleFactor, scaleFactor, pivot = Offset.Zero) {
            // The card, with the beat grid on it as Spotify's: a thin line
            // down it each beat, brighter each bar.
            val card = androidx.compose.ui.geometry.RoundRect(
                picture.cardFrom * 340f, 0f, picture.cardTo * 340f, 230f,
                androidx.compose.ui.geometry.CornerRadius(12f),
            )
            drawRoundRect(
                Color(0x0FFFFFFF),
                topLeft = Offset(card.left, 0f),
                size = androidx.compose.ui.geometry.Size(card.width, 230f),
                cornerRadius = androidx.compose.ui.geometry.CornerRadius(12f),
            )
            clipPath(Path().apply { addRoundRect(card) }) {
                drawPath(paths[1], Color(0x12FFFFFF), alpha = 1f - left, style = Stroke(1f))
                drawPath(paths[0], Color(0x30FFFFFF), alpha = 1f - left, style = Stroke(1f))
            }
            clipRect(0f, 0f, 340f, 115f) {
                if (outLoading) {
                    skeletonWaveform(0f, 115f, shimmer)
                } else {
                    scale(zoomed, 1f, pivot = Offset(170f, 0f)) {
                        translate(left = -340f + shown[0].value) {
                            drawPath(paths[2], Color(color.outWave.toInt()))
                            drawPath(paths[3], Color(color.low.toInt()))
                        }
                    }
                }
            }
            clipRect(0f, 115f, 340f, 230f) {
                if (inLoading) {
                    skeletonWaveform(115f, 230f, shimmer)
                } else {
                    scale(zoomed, 1f, pivot = Offset(170f, 0f)) {
                        translate(left = -340f + shown[1].value) {
                            drawPath(paths[4], Color(color.inWave.toInt()))
                            drawPath(paths[5], Color(color.low.toInt()))
                        }
                    }
                }
            }
            // While a song is dragged, as Spotify's: each song's beats between
            // the two, a dot each and a green mark each bar, the song going
            // out's above and the one coming in's below, each moving with its
            // song, so they line up again where it snaps.
            // The marks are the song's own beats (Rust's `marks`), so they
            // stay on it wherever it is dragged.
            if ((dragSide >= 0 || showBeats) && step > 0f) {
                for (side in 0..1) {
                    val marks = if (side == 0) picture.outMarks else picture.inMarks
                    val y = if (side == 0) 108f else 122f
                    var i = 0
                    while (i + 1 < marks.size) {
                        val x = marks[i] + shown[side].value
                        val n = marks[i + 1].toInt()
                        i += 2
                        if (x < -4f || x > 344f || n.mod(every) != 0) continue
                        if (n.mod(major) == 0) drawLine(Color(0xFF1ED760), Offset(x, y - 4.5f), Offset(x, y + 4.5f), 2f)
                        else drawCircle(Color(0x90FFFFFF), 1.5f, Offset(x, y))
                    }
                }
            }
            // When each song sings, bright where it is heard and faint where
            // the mix takes it out.
            for (side in 0..1) {
                val at = (vocalsAt(side) ?: if (side == 0) 1f else 0f).coerceIn(0f, 1f) * 340f
                val pink = Color(color.vocals.toInt())
                val (before, after) = if (side == 0) pink to pink.copy(alpha = 0.25f) else pink.copy(alpha = 0.25f) to pink
                for ((from, to, tint) in listOf(Triple(0f, at, before), Triple(at, 340f, after))) {
                    clipRect(from, 0f, to, 230f) {
                        scale(zoomed, 1f, pivot = Offset(170f, 0f)) {
                            translate(left = -340f + shown[side].value) { drawPath(paths[13 + side], tint) }
                        }
                    }
                }
            }
            // The loop: its box over the song going out, and the faint copies
            // of it through the rest of the mix.
            val loop = Color(color.looping.toInt())
            drawPath(paths[12], Color(0x994A361C))
            drawPath(paths[11], Color(0x66B8741A))
            drawPath(paths[11], loop, style = Stroke(2f, join = StrokeJoin.Round))
            drawPath(paths[6], Color(color.effect.toInt()), style = Stroke(2f, cap = StrokeCap.Round, join = StrokeJoin.Round))
            drawPath(paths[7], Color(color.filter.toInt()), style = Stroke(2f, cap = StrokeCap.Round, join = StrokeJoin.Round))
            drawPath(paths[8], Color(color.bass.toInt()), style = Stroke(2f, cap = StrokeCap.Round, join = StrokeJoin.Round))
            drawPath(paths[9], Color(color.volume.toInt()), style = Stroke(2f, cap = StrokeCap.Round, join = StrokeJoin.Round))
            // The middle of the mix, where its effects turn: a lighter line
            // than the grid's, ending at the top of the length button.
            clipRect(0f, 0f, 340f, 230f - 20.dp.toPx() / scaleFactor) {
                drawPath(paths[10], Color(0xB0FFFFFF), style = Stroke(1f))
            }
            if (playhead in 0f..1f) {
                val x = playhead * 340f
                drawLine(Color(0xFF1ED760), Offset(x, 0f), Offset(x, 230f), 2f)
            }
        }
    }
    val density = LocalDensity.current
    for (side in 0..1) {
        val at = vocalsAt(side) ?: continue
        VocalsHandle(
            incoming = side == 1,
            tint = Color(picture.palette.vocals.toInt()),
            modifier = Modifier
                .align(if (side == 0) Alignment.TopStart else Alignment.BottomStart)
                // Clear of the length button at the bottom.
                .offset(
                    x = with(density) { (size.width * at).toDp() } - VOCALS_HANDLE / 2,
                    y = if (side == 0) 0.dp else (-20).dp,
                )
                .size(VOCALS_HANDLE, with(density) { (size.height / 2).toDp() } - if (side == 0) 20.dp else 40.dp)
                .pointerInput(side, picture) {
                    var finger = 0f
                    detectHorizontalDragGestures(
                        onDragStart = { finger = (vocalsAt(side) ?: 0f) * 340f },
                        onDragEnd = {
                            val card = picture.cardTo - picture.cardFrom
                            vocalsDragged?.let { (_, x) -> onMoveVocals(side, ((x - picture.cardFrom) / card).toDouble()) }
                        },
                        onDragCancel = { vocalsDragged = null },
                    ) { change, amount ->
                        change.consume()
                        finger += amount / scaleFactor
                        val left = picture.cardFrom * 340f
                        val next = (left + snapped(finger - left)).coerceIn(left, picture.cardTo * 340f) / 340f
                        if (next != vocalsAt(side)) haptics.performHapticFeedback(HapticFeedbackType.SegmentFrequentTick)
                        vocalsDragged = side to next
                    }
                },
        )
    }
    // The arrows at the ends of the song tapped.
    for (side in 0..1) {
        val on by animateFloatAsState(if (arrowsFor == side) 1f else 0f, tween(150), label = "arrows")
        if (on <= 0f) continue
        val middle = with(density) { (size.height * (if (side == 0) 0.25f else 0.75f)).toDp() }
        for (right in listOf(false, true)) {
            Box(
                Modifier
                    .align(if (right) Alignment.TopEnd else Alignment.TopStart)
                    .offset(y = middle - 16.dp)
                    .padding(horizontal = 4.dp)
                    .graphicsLayer { alpha = on }
                    .size(28.dp, 32.dp)
                    .clip(Tonearm.iconShape)
                    .background(Color(0xFF48484D))
                    // A tap moves a beat; held, 10 ms at a time until let go.
                    .pointerInput(side, right, picture.span, step) {
                        awaitEachGesture {
                            awaitFirstDown()
                            var ended = false
                            val up = withTimeoutOrNull(FINE_HOLD_MS) { waitForUpOrCancellation().also { ended = true } }
                            if (ended) {
                                if (up != null) nudge(side, if (right) 1 else -1)
                                return@awaitEachGesture
                            }
                            while (!ended) {
                                nudgeFine(side, right)
                                withTimeoutOrNull(FINE_REPEAT_MS) { waitForUpOrCancellation(); ended = true }
                            }
                        }
                    },
                contentAlignment = Alignment.Center,
            ) {
                Canvas(Modifier.size(12.dp)) {
                    // This canvas's own size: a bare `size` here is the
                    // picture's, which drew the arrow far outside its box.
                    val w = this.size.width
                    val chevron = Path().apply {
                        if (right) {
                            moveTo(w * 0.33f, w * 0.17f); lineTo(w * 0.67f, w * 0.5f); lineTo(w * 0.33f, w * 0.83f)
                        } else {
                            moveTo(w * 0.67f, w * 0.17f); lineTo(w * 0.33f, w * 0.5f); lineTo(w * 0.67f, w * 0.83f)
                        }
                    }
                    drawPath(chevron, Color.White, style = Stroke(1.8.dp.toPx(), cap = StrokeCap.Round, join = StrokeJoin.Round))
                }
            }
        }
    }
    }
}
