package app.tonearm

import android.content.Context
import android.os.Build
import android.provider.Settings
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.detectHorizontalDragGestures
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.StrokeJoin
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.drawscope.scale
import androidx.compose.ui.graphics.vector.PathParser
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import uniffi.tonearm_android.CastKind
import uniffi.tonearm_android.CastState
import uniffi.tonearm_android.ConnectView

/**
 * The devices' icons, the desktop's `DeviceIcons` (ui/app.slint), as
 * outlines in a 24 unit box. The icon font has none for devices.
 */
object DeviceKind {
    const val SPEAKER = 0
    const val SCREEN = 1
    const val GROUP = 2
    const val COMPUTER = 3
    const val PHONE = 4
    const val HEADPHONES = 5
    /** Playing here: a speaker with a device behind it. */
    const val HERE = 6

    fun of(kind: CastKind?): Int = when (kind) {
        CastKind.SPEAKER -> SPEAKER
        CastKind.SCREEN -> SCREEN
        CastKind.GROUP -> GROUP
        else -> PHONE
    }

    /** A Tonearm Connect device's kind, as the hub names it. */
    fun of(kind: String?): Int = if (kind == "computer") COMPUTER else PHONE

    fun shape(kind: Int): String = when (kind) {
        SPEAKER -> "M8 3h8a2 2 0 0 1 2 2v14a2 2 0 0 1-2 2H8a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2zM12 10.5a3.5 3.5 0 1 0 0 7a3.5 3.5 0 1 0 0-7zM12 6.5h.01"
        SCREEN -> "M4.5 5h15A1.5 1.5 0 0 1 21 6.5v10a1.5 1.5 0 0 1-1.5 1.5h-15A1.5 1.5 0 0 1 3 16.5v-10A1.5 1.5 0 0 1 4.5 5zM8.5 21h7"
        GROUP -> "M4 4h5a1.5 1.5 0 0 1 1.5 1.5v13A1.5 1.5 0 0 1 9 20H4a1.5 1.5 0 0 1-1.5-1.5v-13A1.5 1.5 0 0 1 4 4zM15 4h5a1.5 1.5 0 0 1 1.5 1.5v13A1.5 1.5 0 0 1 20 20h-5a1.5 1.5 0 0 1-1.5-1.5v-13A1.5 1.5 0 0 1 15 4zM6.5 12a2 2 0 1 0 0 4a2 2 0 1 0 0-4zM17.5 12a2 2 0 1 0 0 4a2 2 0 1 0 0-4z"
        COMPUTER -> "M5.5 5h13A1.5 1.5 0 0 1 20 6.5V15H4V6.5A1.5 1.5 0 0 1 5.5 5zM2.5 18.5h19"
        HEADPHONES -> "M3.5 16v-3.5a8.5 8.5 0 0 1 17 0V16M3.5 15.5A1.5 1.5 0 0 1 5 14h1.5a1 1 0 0 1 1 1v5a1 1 0 0 1-1 1H5a1.5 1.5 0 0 1-1.5-1.5zM20.5 15.5A1.5 1.5 0 0 0 19 14h-1.5a1 1 0 0 0-1 1v5a1 1 0 0 0 1 1H19a1.5 1.5 0 0 0 1.5-1.5z"
        HERE -> "M11.5 3h7A1.5 1.5 0 0 1 20 4.5v15a1.5 1.5 0 0 1-1.5 1.5h-7A1.5 1.5 0 0 1 10 19.5v-15A1.5 1.5 0 0 1 11.5 3zM15 11.5a2.5 2.5 0 1 0 0 5a2.5 2.5 0 1 0 0-5zM15 7h.01M7 5.5H5.5A1.5 1.5 0 0 0 4 7v10a1.5 1.5 0 0 0 1.5 1.5H7"
        else -> "M7.5 2.5h9A1.5 1.5 0 0 1 18 4v16a1.5 1.5 0 0 1-1.5 1.5h-9A1.5 1.5 0 0 1 6 20V4a1.5 1.5 0 0 1 1.5-1.5zM11 18.5h2"
    }

    /** Where it plays, for the Devices buttons: the other device, else
     *  headphones, else this phone's own. */
    fun playing(cast: CastState?, connect: ConnectView?, output: OutputDevice?): Int {
        val active = cast?.devices?.getOrNull(cast.active)
        return when {
            !connect?.remote.isNullOrEmpty() -> of(connect.remoteKind)
            active != null -> of(active.kind)
            output != null -> HEADPHONES
            else -> HERE
        }
    }
}

/** A device's icon, at its role's size like a glyph and the icon font's line
 *  weight (1.5 units of 24) unless `weight` says otherwise. */
@Composable
fun DeviceIcon(kind: Int, tone: IconTone, role: IconRole = IconRole.Control, weight: Float = 1.5f, modifier: Modifier = Modifier) {
    val path = remember(kind) { PathParser().parsePathString(DeviceKind.shape(kind)).toPath() }
    Canvas(modifier.size(role.size)) {
        val s = this.size.width / 24f
        scale(s, pivot = Offset.Zero) {
            drawPath(path, tone.color, style = Stroke(weight, cap = StrokeCap.Round, join = StrokeJoin.Round))
        }
    }
}

/** What the phone is called to a speaker: the name set in Settings, else
 *  the model. */
fun phoneName(context: Context): String {
    val named = runCatching { Settings.Global.getString(context.contentResolver, "device_name") }.getOrNull()
    return named?.takeIf { it.isNotBlank() } ?: Build.MODEL
}

/**
 * The Devices sheet, as the desktop's panel: a card with where the music
 * plays now (the headphones by name when they are on) and a way into a
 * Party, then every other device to move it to, this phone first. Picking
 * one closes the sheet; the mini player's line shows the move.
 */
@Composable
fun CastSheet(
    cast: CastState?,
    connect: ConnectView?,
    output: OutputDevice?,
    inParty: Boolean,
    onPick: (Int) -> Unit,
    onVolume: (Float) -> Unit,
    onConnectPick: (Int) -> Unit,
    onConnectOn: () -> Unit,
    onSignIn: () -> Unit,
    onParty: () -> Unit,
    onClose: () -> Unit,
) {
    val devices = cast?.devices.orEmpty()
    val active = cast?.active ?: -1
    val casting = active in devices.indices
    val remote = connect?.remote.orEmpty()
    val lines = connect?.devices.orEmpty()
    val others = lines.size + (if (casting) 1 else 0) + devices.size - (if (casting) 1 else 0)
    Column(
        Modifier
            .fillMaxWidth()
            .clip(Tonearm.sheetShape)
            .background(Tonearm.raised)
            .navigationBarsPadding()
            .padding(top = 10.dp),
    ) {
        GrabBar(Modifier.align(Alignment.CenterHorizontally))
        Column(Modifier.heightIn(max = 600.dp).verticalScroll(rememberScrollState())) {
            Title("Devices", size = 20.sp, weight = FontWeight.Bold, modifier = Modifier.padding(horizontal = 20.dp, vertical = 14.dp))
            // The card: where it plays now.
            Column(
                Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 8.dp)
                    .clip(Tonearm.panelShape)
                    .background(Color(0x0DFFFFFF)),
            ) {
                val kind = DeviceKind.playing(cast, connect, output)
                when {
                    remote.isNotEmpty() -> CastLine(remote, "Tonearm Connect", kind, true, null)
                    casting -> CastLine(
                        devices[active].name,
                        if (cast?.connecting == true) "Connecting…" else "Casting from this phone",
                        kind, true, null,
                    )
                    output != null -> CastLine(output.name, "This phone", kind, true, null)
                    else -> CastLine("This phone", Build.MODEL, kind, true, null)
                }
                if (casting) Volume(cast?.volume ?: 0f, onVolume)
                Row(
                    Modifier.fillMaxWidth().padding(start = 12.dp, end = 12.dp, top = 2.dp, bottom = 12.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Dim(if (inParty) "You're in a Party" else "Listen with friends anywhere", 12.sp, modifier = Modifier.weight(1f))
                    PillButton(if (inParty) "Open Party" else "Start a Party") { onParty() }
                }
            }
            Title(
                if (others == 0) "No other devices found" else "Select a device",
                size = 16.sp, weight = FontWeight.Bold,
                modifier = Modifier.padding(start = 20.dp, end = 20.dp, top = 18.dp, bottom = 6.dp),
            )
            // While casting, this phone first, right under the one playing.
            // (While another of the account's devices plays, Tonearm Connect
            // lists this phone first itself.)
            if (casting) {
                CastLine(
                    "This phone", output?.name ?: Build.MODEL,
                    if (output != null) DeviceKind.HEADPHONES else DeviceKind.PHONE, false,
                ) { onPick(-1); onClose() }
            }
            lines.forEachIndexed { i, line ->
                CastLine(
                    if (line.here) "This phone" else line.name,
                    line.line,
                    if (line.here && output != null) DeviceKind.HEADPHONES else DeviceKind.of(line.kind),
                    false,
                ) { onConnectPick(i); onClose() }
            }
            devices.indices.filter { it != active }.forEach { i ->
                val device = devices[i]
                CastLine(
                    device.name,
                    if (device.kind == CastKind.GROUP) "Speaker group" else device.model,
                    DeviceKind.of(device.kind), false,
                ) { onPick(i); onClose() }
            }
            if (!LocalNetwork.allowed) {
                val context = LocalContext.current
                CastLine(
                    "Speakers and TVs", "Allow nearby devices in Android's settings to see them",
                    DeviceKind.SPEAKER, false,
                ) { LocalNetwork.openSettings(context) }
            }
            // Signed out, or Tonearm Connect off: the account's other devices
            // as a line of their own, saying what a tap does.
            if (connect?.signedIn != true || connect.on != true) {
                val signedIn = connect?.signedIn == true
                CastLine(
                    "Your other devices",
                    if (!signedIn) "Sign in to Tonearm to see and control them"
                    else "Turn on Tonearm Connect to see and control them",
                    DeviceKind.PHONE, false,
                    if (signedIn) onConnectOn else onSignIn,
                )
            } else if (others == 0) {
                // Signed in with nothing to move to: what would make devices show up.
                Dim(
                    if (connect.live != true) "Connecting to your other devices…"
                    else "Open Tonearm on another device signed in to your account, or check that speakers and TVs are on the same Wi-Fi.",
                    14.sp, lines = 4,
                    modifier = Modifier.padding(horizontal = 20.dp, vertical = 4.dp),
                )
            }
            Dim(
                "Your devices show up wherever they are. Speakers and TVs show up on the same Wi-Fi.", 12.sp, lines = 2,
                modifier = Modifier.padding(start = 20.dp, end = 20.dp, top = 14.dp, bottom = 18.dp),
            )
        }
    }
}

/** A device, or this phone: its icon, name and what it is, with a dot
 *  while it is the one playing. No `onClick`: only shown, as the one
 *  playing. */
@Composable
private fun CastLine(
    title: String,
    subtitle: String,
    kind: Int,
    active: Boolean,
    onClick: (() -> Unit)?,
) {
    Row(
        Modifier
            .fillMaxWidth()
            .padding(horizontal = 8.dp)
            .clip(Tonearm.rowShape)
            .then(if (onClick == null) Modifier else Modifier.clickable(onClick = onClick))
            .heightIn(min = 56.dp)
            .padding(horizontal = 12.dp, vertical = 6.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        DeviceIcon(kind, if (active) IconTone.On else IconTone.Idle, weight = 1.6f)
        Column(Modifier.weight(1f).padding(horizontal = 12.dp)) {
            Title(
                title, size = 14.sp,
                color = if (active) Tonearm.accent else Tonearm.text,
                weight = if (active) FontWeight.SemiBold else FontWeight.Normal,
            )
            if (subtitle.isNotEmpty()) Dim(subtitle, 12.sp)
        }
        if (active) Box(Modifier.size(6.dp).clip(CircleShape).background(Tonearm.accent))
    }
}

/** The device's volume: a thin bar to drag or tap, in the seek bar's way.
 *  The level is sent as it moves, not faster than the device can take it. */
@Composable
private fun Volume(level: Float, onChange: (Float) -> Unit) {
    var dragging by remember { mutableStateOf<Float?>(null) }
    // Where the last drag left it, until the device's own level catches up.
    var set by remember { mutableStateOf<Float?>(null) }
    var width by remember { mutableIntStateOf(1) }
    val sent = remember { longArrayOf(0L) }
    LaunchedEffect(level) { if (dragging == null) set = null }
    val shown = dragging ?: set ?: level
    fun send(v: Float, force: Boolean) {
        val now = System.currentTimeMillis()
        if (force || now - sent[0] > 150) {
            sent[0] = now
            onChange(v)
        }
    }
    Row(Modifier.fillMaxWidth().padding(horizontal = 20.dp), verticalAlignment = Alignment.CenterVertically) {
        Icon(Icons.speakerHigh, role = IconRole.Control, tone = IconTone.Idle)
        Box(
            Modifier
                .weight(1f)
                .padding(start = 14.dp)
                .height(36.dp)
                .onSizeChanged { width = it.width.coerceAtLeast(1) }
                .pointerInput(Unit) {
                    detectTapGestures { offset ->
                        val v = (offset.x / width).coerceIn(0f, 1f)
                        set = v
                        send(v, true)
                    }
                }
                .pointerInput(Unit) {
                    detectHorizontalDragGestures(
                        onDragStart = { dragging = (it.x / width).coerceIn(0f, 1f) },
                        onDragEnd = {
                            dragging?.let { v -> set = v; send(v, true) }
                            dragging = null
                        },
                        onDragCancel = { dragging = null },
                    ) { change, _ ->
                        val v = (change.position.x / width).coerceIn(0f, 1f)
                        dragging = v
                        send(v, false)
                    }
                },
            contentAlignment = Alignment.CenterStart,
        ) {
            Box(Modifier.fillMaxWidth().height(3.dp).clip(Tonearm.barShape).background(Tonearm.line)) {
                Box(Modifier.fillMaxWidth(shown.coerceIn(0f, 1f)).fillMaxHeight().background(Tonearm.text))
            }
        }
    }
}
