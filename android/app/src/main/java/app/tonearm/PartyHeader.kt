package app.tonearm

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.animation.animateContentSize
import androidx.compose.animation.core.tween
import androidx.compose.animation.togetherWith
import androidx.compose.foundation.border
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.foundation.clickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.interaction.collectIsPressedAsState
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.Text
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.platform.LocalClipboard
import androidx.compose.ui.platform.toClipEntry
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.google.mlkit.vision.barcode.common.Barcode
import com.google.mlkit.vision.codescanner.GmsBarcodeScannerOptions
import com.google.mlkit.vision.codescanner.GmsBarcodeScanning
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.async
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import uniffi.tonearm_android.PartyAsk
import uniffi.tonearm_android.PartyLook
import uniffi.tonearm_android.PartyModes
import uniffi.tonearm_android.PartyPerson
import uniffi.tonearm_android.PartyTv
import uniffi.tonearm_android.PartyView
import uniffi.tonearm_android.QrMatrix
import uniffi.tonearm_android.Tonearm as Core

// The Party (docs/party.md) at the top of the queue, as the desktop's party
// box in ui/app.slint has it. Keep the two alike.

/** Avatar colours, picked by name for someone the core gave none: the core's
 *  own, in its party_people.rs. */
private val PARTY_COLOURS = longArrayOf(0xFFE0565B, 0xFF4C8DF6, 0xFF3FB27F, 0xFFE39B3B, 0xFF9B6BE0, 0xFF2BB3C0)

fun partyColour(name: String) = Color(PARTY_COLOURS[Math.floorMod(name.hashCode(), PARTY_COLOURS.size)])

/** A member's round letter avatar. */
@Composable
fun PartyAvatar(name: String, size: Dp, ring: Color? = null, colour: Color = partyColour(name)) {
    Box(
        Modifier.size(size).clip(CircleShape).background(colour)
            .then(if (ring != null) Modifier.border(2.dp, ring, CircleShape) else Modifier),
        contentAlignment = Alignment.Center,
    ) {
        // Sized from the circle, not the phone's font size setting: a larger
        // setting would grow the letter past the circle, and the Box would
        // squeeze its line from the bottom, pushing the letter low. One em
        // tall, trimmed, so the letter sits in the middle on any phone.
        val letter = with(androidx.compose.ui.platform.LocalDensity.current) { (size * 0.44f).toSp() }
        Text(
            name.firstOrNull()?.uppercase() ?: "?",
            modifier = Modifier.wrapContentSize(unbounded = true),
            style = TextStyle(
                color = Color.White,
                fontFamily = Tonearm.font,
                fontWeight = FontWeight.Bold,
                fontSize = letter,
                lineHeight = letter,
                platformStyle = androidx.compose.ui.text.PlatformTextStyle(includeFontPadding = false),
                lineHeightStyle = androidx.compose.ui.text.style.LineHeightStyle(
                    alignment = androidx.compose.ui.text.style.LineHeightStyle.Alignment.Center,
                    trim = androidx.compose.ui.text.style.LineHeightStyle.Trim.Both,
                ),
            ),
        )
    }
}

/** How this phone shows in a Party: your first name,
 *  else the phone's own name as set in Settings ("Eli's S22 Ultra"), else
 *  its model. The profile can take a network fetch, so it gets 3 seconds,
 *  not the whole join's patience on a poor connection. */
private suspend fun myName(core: Core, context: android.content.Context): String {
    // Not a child of the caller: a blocked fetch can't be cancelled, and a
    // child would hold the timeout until it ended anyway.
    val fetch = kotlinx.coroutines.CoroutineScope(Dispatchers.IO).async { runCatching { core.you()?.name }.getOrNull() }
    val profile = kotlinx.coroutines.withTimeoutOrNull(3000) { fetch.await() }
    profile?.trim()?.split(" ")?.firstOrNull()?.takeIf { it.isNotBlank() }?.let { return it }
    val device = runCatching {
        android.provider.Settings.Global.getString(context.contentResolver, android.provider.Settings.Global.DEVICE_NAME)
    }.getOrNull()
    return device?.trim()?.takeIf { it.isNotBlank() } ?: android.os.Build.MODEL
}

/** A Party's code from a link that opened the app, until the screen has asked about it. */
object PartyLinks {
    var pending by mutableStateOf<String?>(null)
}

/**
 * What the Party header shows, kept above the queue sheet: the header is an
 * item in the queue's list, which drops it when it scrolls away, and the
 * sheet comes and goes. Kept here, the invite card shows once when a Party
 * starts, not each time the queue opens, and a half-typed code survives.
 */
class PartyUi {
    /** Where starting, joining and the rest run: as long-lived as this, not
     *  the header's own scope, which ends when the header scrolls away or
     *  the sheet closes. That left "Joining…" stuck for good, and every
     *  later press ignored, when the queue closed mid join. */
    val scope = kotlinx.coroutines.CoroutineScope(kotlinx.coroutines.SupervisorJob() + Dispatchers.Main)
    var party by mutableStateOf<PartyView?>(null)
    var joining by mutableStateOf(false)
    var busy by mutableStateOf(false)
    var error by mutableStateOf("")
    var invite by mutableStateOf(false)
    var members by mutableStateOf(false)
    var menu by mutableStateOf(false)
    var code by mutableStateOf("")
    /** The Party button in the queue or Devices was pressed: Start a Party
     *  or Join a Party (PartyChooser). */
    var chooser by mutableStateOf(false)
    /** The Party's sheet: the invite, the members and the rest, opened
     *  from the Party button at the top of the queue (PartySheet). */
    var sheet by mutableStateOf(false)
    /** The sheet's settings page is showing, in place of the Party. */
    var settings by mutableStateOf(false)
    /** A Party looked at and not yet joined: the join sheet shows for it. */
    var asking by mutableStateOf<PartyLook?>(null)
    private var seen: ULong? = null
    /** The Party whose invite card has shown by itself already. */
    private var invited: String? = null

    private fun show(now: PartyView?, version: ULong) {
        // The host sees the invite once, as soon as the Party starts.
        if (now != null && now.host && invited != now.code) invite = true
        if (now != null) invited = now.code
        if (now == null) { invite = false; members = false; menu = false; sheet = false; settings = false }
        party = now
        seen = version
    }

    /** Looks at the Party in `text` (a code or a link) without joining it,
     *  and shows the join sheet. A bad code or an ended Party says what
     *  joining it would have said, to `onError`, and shows no sheet, as does
     *  being in a Party already. */
    fun ask(core: Core, text: String, onError: (String) -> Unit = { error = it }) {
        if (busy) return
        core.partyAlready(text)?.let {
            onError(it)
            return
        }
        busy = true
        error = ""
        scope.launch {
            try {
                val result = withContext(Dispatchers.IO) { runCatching { core.partyLook(text) } }
                result.getOrNull()?.let { asking = it; chooser = false; joining = false }
                    ?: onError(result.exceptionOrNull()?.message ?: "Couldn't join that Party")
            } finally {
                busy = false
            }
        }
    }

    /** Joins the Party the sheet showed, then applies where to listen. A
     *  failure goes to `onError` and leaves the sheet up. */
    fun join(core: Core, context: android.content.Context, look: PartyLook, here: Boolean, onError: (String) -> Unit) {
        if (busy) return
        busy = true
        scope.launch {
            try {
                val name = myName(core, context)
                val result = withContext(Dispatchers.IO) {
                    runCatching {
                        core.partyJoin(look.code, name)
                        core.partyListenHere(here)
                    }
                }
                val failure = result.exceptionOrNull()
                if (failure != null) onError(failure.message ?: "Couldn't join that Party")
                else { asking = null; joining = false; code = "" }
            } finally {
                busy = false
            }
        }
    }

    /** Reads the Party at once. Only a lock in the core, so fine on the
     *  main thread: the header opens as it is, never Start a Party first. */
    fun refresh(core: Core) {
        val version = core.partyVersion()
        if (version != seen) show(core.party(), version)
    }

    /** Keeps following the Party while the queue shows. */
    suspend fun follow(core: Core) {
        while (true) {
            val read = withContext(Dispatchers.IO) {
                val version = core.partyVersion()
                version to (if (version != seen) core.party() else null)
            }
            if (read.first != seen) show(read.second, read.first)
            delay(400)
        }
    }
}

/**
 * The Party at the top of the queue, while in one: its members' avatars,
 * its name and a line under, as one button that opens the Party's sheet.
 * Kept out of the list, so it shows whatever the list's scroll.
 */
@Composable
fun PartyBar(ui: PartyUi, modifier: Modifier = Modifier) {
    val p = ui.party ?: return
    Row(
        modifier.fillMaxWidth().height(60.dp).clip(Tonearm.iconShape)
            .background(Tonearm.hover).border(1.dp, Tonearm.line, Tonearm.iconShape)
            .clickable { ui.sheet = true }
            .padding(start = 12.dp, end = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        PartyFaces(p, ring = Tonearm.bg)
        Column(Modifier.weight(1f).padding(start = 10.dp, end = 8.dp)) {
            Title(p.name, size = 16.sp, weight = FontWeight.Bold)
            Dim(listOf(p.modeName, p.turn.ifEmpty { partyLine(p) }).filter { it.isNotEmpty() }.joinToString(" • "), 13.sp)
        }
        Icon(Icons.right, role = IconRole.Small, tone = IconTone.Idle)
    }
}

/** The first few members, overlapping. At least one avatar's room, so the
 *  name beside never shifts as the members come in. */
@Composable
private fun PartyFaces(p: PartyView, ring: Color) {
    val shown = p.members.take(4)
    Box(Modifier.width((shown.size.coerceAtLeast(1) * 18 + 14).dp), contentAlignment = Alignment.CenterStart) {
        shown.forEachIndexed { i, m ->
            Box(Modifier.offset(x = (i * 18).dp)) { PartyAvatar(m.name, 32.dp, ring = ring, colour = Color(m.colour.toInt())) }
        }
    }
}

/**
 * The Party's sheet, rising from the bottom as the Devices and Sleep timer
 * sheets do, and built as they are (same title, labels, rows and padding).
 * Laid out as Spotify's Jam sheet: the Party's name, then + to invite over
 * the members' faces, and on the right settings and End (Leave for a
 * guest). Under it the invite card while shown, and the members. Settings
 * turns the sheet to its settings page (PartySettings).
 */
@Composable
fun PartySheet(core: Core, ui: PartyUi, onAsk: (PartyAsk?) -> Unit) {
    val scope = ui.scope
    val p = ui.party ?: return
    // A new opening starts on the Party, not where the last one was left.
    LaunchedEffect(Unit) { ui.settings = false }
    // End (or Leave) asks first.
    var ending by remember { mutableStateOf(false) }
    if (ending) {
        ConfirmDialog(
            title = if (p.host) "End the Party?" else "Leave the Party?",
            text = if (p.host) "Everyone in it stops listening along, and the invite link stops working."
            else "You can join again with the code or link.",
            confirm = if (p.host) "End" else "Leave",
            danger = true,
            onDismiss = { ending = false },
        ) {
            ending = false
            scope.launch(Dispatchers.IO) { core.partyEnd() }
        }
    }
    androidx.activity.compose.BackHandler(ui.settings) { ui.settings = false }
    // The whole screen's height, below the status bar, as the queue sheet
    // is: both pages keep it, so switching never changes the sheet's size.
    Column(
        Modifier
            .fillMaxSize()
            .statusBarsPadding()
            .padding(top = 8.dp)
            .clip(Tonearm.sheetShape)
            .background(Tonearm.raised)
            .navigationBarsPadding()
            .padding(top = 10.dp),
    ) {
        GrabBar(Modifier.align(Alignment.CenterHorizontally))
        androidx.compose.animation.AnimatedContent(
            ui.settings,
            transitionSpec = {
                val ease = androidx.compose.animation.core.tween<androidx.compose.ui.unit.IntOffset>(260, easing = androidx.compose.animation.core.CubicBezierEasing(0.22f, 1f, 0.36f, 1f))
                val fade = androidx.compose.animation.core.tween<Float>(200)
                // Settings comes in from the right; back goes the other way.
                val way = if (targetState) 1 else -1
                (androidx.compose.animation.slideInHorizontally(ease) { it * way / 3 } + androidx.compose.animation.fadeIn(fade))
                    .togetherWith(androidx.compose.animation.slideOutHorizontally(ease) { -it * way / 3 } + androidx.compose.animation.fadeOut(fade))
                    .using(androidx.compose.animation.SizeTransform(clip = true))
            },
            modifier = Modifier.weight(1f).fillMaxWidth(),
            label = "party page",
        ) { settings ->
            if (settings) {
                Column(Modifier.fillMaxSize().verticalScroll(rememberScrollState()).animateContentSize(tween(260, easing = slideEasing))) {
                    PartySettings(core, ui, p)
                }
            } else {
                PartyPage(core, ui, p, onAsk, onEnd = { ending = true })
            }
        }
    }
}

private val MEMBER_ROW = 56.dp

/** The sheet's first page: a list, for the host to drag the members in, with
 *  all that is above them its first item. */
@Composable
private fun PartyPage(core: Core, ui: PartyUi, p: PartyView, onAsk: (PartyAsk?) -> Unit, onEnd: () -> Unit) {
    val scope = ui.scope
    // Read once: the list drops an item that scrolls away, and this reads files.
    val modes = remember { core.partyModes() }
    val list = rememberLazyListState()
    val drag = remember { RowDrag() }
    val rowPx = with(LocalDensity.current) { MEMBER_ROW.toPx() }
    // A drop shows at once, and nobody coming or going moves the list under
    // a row being dragged.
    var members by remember { mutableStateOf(p.members) }
    LaunchedEffect(p) {
        snapshotFlow { drag.active }.first { !it }
        members = p.members
    }
    fun remove(member: PartyPerson) {
        scope.launch { onAsk(withContext(Dispatchers.IO) { core.partyRemove(member.id) }) }
    }
    Box(Modifier.fillMaxSize()) {
        LazyColumn(
            Modifier.fillMaxSize().rowDrag(
                drag,
                list,
                rowPx,
                members.indices,
                enabled = p.canOrder,
                // One item above the members, and one below.
                place = { info -> (info.index - 1).takeIf { it in members.indices } ?: -1 },
            ) { a, b ->
                val id = members[a].id
                members = members.toMutableList().apply { add(b, removeAt(a)) }
                scope.launch {
                    withContext(Dispatchers.IO) { core.partyMoveMember(id, b.toUInt()) }
                    ui.refresh(core)
                }
            },
            state = list,
            userScrollEnabled = !drag.active,
        ) {
            item { PartyHead(core, ui, p, modes, onEnd) }
            // Without keys, which would scroll the list along with a member
            // dragged from its top.
            itemsIndexed(members) { i, m ->
                PartyMemberRow(m, removable = p.host && !m.host, handle = p.canOrder, Modifier.rowShift(drag, i, rowPx)) { remove(m) }
            }
            item { Spacer(Modifier.height(12.dp)) }
        }
        // The raised copy, riding on the finger, kept within the view.
        members.getOrNull(drag.from)?.let { m ->
            PartyMemberRow(m, removable = p.host && !m.host, handle = true, Modifier.liftedAt(drag, rowPx), lifted = true) {}
        }
    }
}

/** A member: their avatar, name and line, Remove for the host, and the
 *  handle to drag them by while the host sets whose turn is next. */
@Composable
private fun PartyMemberRow(m: PartyPerson, removable: Boolean, handle: Boolean, modifier: Modifier, lifted: Boolean = false, onRemove: () -> Unit) {
    Row(
        modifier.fillMaxWidth().padding(horizontal = 8.dp).height(MEMBER_ROW).raisedRow(lifted)
            .padding(start = 12.dp, end = if (handle) 0.dp else 12.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        PartyAvatar(m.name, 36.dp, colour = Color(m.colour.toInt()))
        Column(Modifier.weight(1f).padding(horizontal = 12.dp)) {
            Title(m.name, size = 14.sp)
            if (m.line.isNotEmpty()) Dim(m.line, 12.sp)
        }
        if (removable) PillButton("Remove", onClick = onRemove)
        if (handle) DragHandle()
    }
}

/** All that is above the members: the Party's name and buttons, the invite
 *  card while shown, and the mode. */
@Composable
private fun PartyHead(core: Core, ui: PartyUi, p: PartyView, modes: PartyModes, onEnd: () -> Unit) {
    val clipboard = LocalClipboard.current
    val scope = ui.scope
    // The invite card opening or closing slides what is under it.
    Column(Modifier.fillMaxWidth().animateContentSize(tween(260, easing = slideEasing))) {
        Title(p.name, size = 20.sp, weight = FontWeight.Bold, modifier = Modifier.padding(horizontal = 20.dp, vertical = 14.dp))
        Row(Modifier.fillMaxWidth().padding(start = 20.dp, end = 20.dp, bottom = 8.dp), verticalAlignment = Alignment.CenterVertically) {
            // + to invite, with the members' faces tucked behind it: the
            // + and every face are one press, showing the invite.
            val shown = p.members.take(5)
            Row(
                Modifier.clip(Tonearm.barShape).clickable { ui.invite = !ui.invite }, // round: the + and faces, one press
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Box(Modifier.size(36.dp).clip(CircleShape).background(Tonearm.hover), contentAlignment = Alignment.Center) {
                    PlusMark()
                }
                Box(Modifier.offset(x = (-4).dp).width((shown.size * 26 + 10).dp).height(36.dp), contentAlignment = Alignment.CenterStart) {
                    shown.forEachIndexed { i, m ->
                        Box(Modifier.offset(x = (i * 26).dp)) { PartyAvatar(m.name, 36.dp, ring = Tonearm.raised, colour = Color(m.colour.toInt())) }
                    }
                }
            }
            Spacer(Modifier.weight(1f))
            Box(
                // Just the icon, as the queue's Party button.
                Modifier.size(40.dp).clip(Tonearm.iconShape).clickable { ui.settings = true }, // round: settings
                contentAlignment = Alignment.Center,
            ) { Icon(Icons.settings, role = IconRole.Control) }
            Spacer(Modifier.width(6.dp))
            Box(
                Modifier.height(36.dp).clip(Tonearm.iconShape).background(Tonearm.hover)
                    .clickable(onClick = onEnd)
                    .padding(horizontal = 16.dp),
                contentAlignment = Alignment.Center,
            ) {
                Text(if (p.host) "End" else "Leave", color = Color(0xFFFF8095), fontFamily = Tonearm.font, fontWeight = FontWeight.SemiBold, fontSize = 14.sp)
            }
        }
        if (p.note.isNotEmpty()) Dim(p.note, 12.sp, lines = 2, modifier = Modifier.padding(horizontal = 20.dp, vertical = 4.dp))
        if (ui.invite) {
            Column(Modifier.padding(start = 20.dp, end = 20.dp, top = 8.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                InviteCard(
                    p,
                    qr = remember(p.code) { core.partyQr(p.code) },
                    onCopy = { scope.launch { clipboard.setClipEntry(android.content.ClipData.newPlainText("Party link", p.link).toClipEntry()) } },
                    onClose = { ui.invite = false },
                )
                // Friends to invite straight to the Party (docs/friends.md).
                if (p.host) InviteFriends(core)
            }
        }
        // One that can't be used here is refused: the row says the mode there is again.
        var refused by remember { mutableIntStateOf(0) }
        key(refused) {
            ChoiceSetting(
                "Party mode", "", modes.names, p.mode.toInt(),
                Modifier.padding(horizontal = 20.dp, vertical = 10.dp), modes.abouts, enabled = p.host,
            ) { scope.launch(Dispatchers.IO) { if (!core.partySetMode(it.toUInt())) refused++ } }
        }
        PartyLabel("Members", top = 8.dp)
        if (p.canOrder) PartyLabel("Drag to set whose turn is next")
    }
}

/** A section's small grey heading, as the Devices sheet's. */
@Composable
private fun PartyLabel(text: String, top: Dp = 0.dp) {
    Dim(text, 12.sp, modifier = Modifier.padding(start = 20.dp, end = 20.dp, top = top, bottom = 6.dp))
}

/** The sheet's settings page, as Spotify's Guest controls, in this sheet's
 *  look: back and the title, then Settings' own switch rows (as the
 *  Collaborate sheet has them). The host has guest controls and what the
 *  TV shows; a guest whether this phone plays too. */
@Composable
private fun PartySettings(core: Core, ui: PartyUi, p: PartyView) {
    val scope = ui.scope
    // Read when the page opens: these change without the Party changing.
    var tv by remember { mutableStateOf(core.partyTv()) }
    var here by remember { mutableStateOf(core.partyListeningHere()) }
    Row(Modifier.fillMaxWidth().padding(start = 8.dp, end = 20.dp, top = 6.dp, bottom = 6.dp), verticalAlignment = Alignment.CenterVertically) {
        Box(
            Modifier.size(40.dp).clip(Tonearm.iconShape).clickable { ui.settings = false }, // round: the back arrow
            contentAlignment = Alignment.Center,
        ) { Icon(Icons.back, role = IconRole.Nav) }
        Title("Party settings", size = 20.sp, weight = FontWeight.Bold, modifier = Modifier.padding(start = 4.dp))
    }
    val row = Modifier.padding(horizontal = 20.dp, vertical = 6.dp)
    if (p.host) {
        PartyLabel("Guests", top = 8.dp)
        SwitchSetting(
            "Play, pause and skip songs", p.othersControl, row,
            subtitle = "Everyone in the Party can control what's playing. Anyone can always add songs.",
        ) { scope.launch(Dispatchers.IO) { core.partySetOthers(it) } }
        // Only while guests can pause at all.
        if (p.othersControl) {
            SwitchSetting(
                "Pause for everyone", p.sharedPause, row,
                subtitle = "When anyone pauses, the whole Party pauses. Off, a guest's pause is just for them, " +
                    "and they come back in where you are. Yours still pauses everyone.",
            ) { scope.launch(Dispatchers.IO) { core.partySetSharedPause(it) } }
        }
    } else {
        PartyLabel("Listening", top = 8.dp)
        SwitchSetting(
            "Play on this phone", here, row,
            subtitle = "Hear the Party here as well as on ${p.members.firstOrNull { it.host }?.name ?: "the host"}'s speaker.",
        ) { on ->
            here = on
            scope.launch(Dispatchers.IO) { core.partyListenHere(on) }
        }
    }
    if (tv.available) {
        PartyLabel("On the TV", top = 14.dp)
        fun setTv(part: Int, on: Boolean) {
            tv = when (part) {
                0 -> tv.copy(qr = on)
                1 -> tv.copy(members = on)
                else -> tv.copy(queue = on)
            }
            scope.launch(Dispatchers.IO) { core.setPartyTv(part.toUInt(), on) }
        }
        SwitchSetting("Join QR code", tv.qr, row) { setTv(0, it) }
        SwitchSetting("Members", tv.members, row) { setTv(1, it) }
        SwitchSetting("Up next", tv.queue, row) { setTv(2, it) }
    }
    Spacer(Modifier.height(12.dp))
}

/** A + drawn as two strokes, as the close mark is: the icon font is cut
 *  down to the glyphs the app uses. */
@Composable
private fun PlusMark() {
    Canvas(Modifier.size(18.dp)) {
        val w = 2.dp.toPx()
        drawLine(Tonearm.text, Offset(size.width / 2, 0f), Offset(size.width / 2, size.height), w, androidx.compose.ui.graphics.StrokeCap.Round)
        drawLine(Tonearm.text, Offset(0f, size.height / 2), Offset(size.width, size.height / 2), w, androidx.compose.ui.graphics.StrokeCap.Round)
    }
}

/** Under the Party's name: how many are in it. */
private fun partyLine(p: PartyView): String =
    if (p.members.size <= 1) "Just you so far" else "${p.members.size} members"

/** "Invite friends to your Party": Copy link and the code on the left,
 *  the QR code on the right, as Spotify's Jam card has them. */
@Composable
private fun InviteCard(p: PartyView, qr: QrMatrix?, onCopy: () -> Unit, onClose: () -> Unit) {
    Column(Modifier.fillMaxWidth().clip(Tonearm.panelShape).background(Color(0x0DFFFFFF))) {
        Row(Modifier.padding(start = 16.dp, top = 14.dp, end = 4.dp, bottom = 12.dp)) {
            Column(Modifier.weight(1f)) {
                Title("Invite friends to your Party", size = 15.sp, weight = FontWeight.Bold)
                Spacer(Modifier.height(4.dp))
                Dim("Copy and share the link, or ask them to scan the QR code with their phone's camera.", 13.sp, lines = 3)
            }
            CloseButton(onClose, tone = IconTone.Idle)
        }
        Box(Modifier.fillMaxWidth().height(1.dp).background(Color(0x14FFFFFF)))
        Row(Modifier.padding(16.dp), verticalAlignment = Alignment.CenterVertically) {
            Column(Modifier.weight(1f), horizontalAlignment = Alignment.CenterHorizontally) {
                PillButton("Copy link", primary = true, onClick = onCopy)
                Spacer(Modifier.height(8.dp))
                Text(p.code, color = Tonearm.dim, fontFamily = Tonearm.font, fontWeight = FontWeight.SemiBold, fontSize = 14.sp, letterSpacing = 1.sp)
            }
            // Held at its size while the QR is drawn, so nothing moves.
            Box(Modifier.size(128.dp).clip(Tonearm.panelShape).background(Color.White)) {
                if (qr != null) PartyQr(qr, Modifier.fillMaxSize())
            }
        }
    }
}

/** A QR code, black on white with its blank border. */
@Composable
private fun PartyQr(qr: QrMatrix, modifier: Modifier) {
    val size = qr.size.toInt()
    Canvas(modifier) {
        val quiet = 2
        val module = this.size.width / (size + quiet * 2)
        for (y in 0 until size) for (x in 0 until size) {
            if (qr.dark[y * size + x]) {
                drawRect(Color.Black, topLeft = Offset((x + quiet) * module, (y + quiet) * module), size = Size(module + 0.5f, module + 0.5f))
            }
        }
    }
}

@Composable
private fun PartyToggle(title: String, on: Boolean, onToggle: () -> Unit) {
    // One slim row with a small switch, so it doesn't crowd the queue.
    Row(
        Modifier.fillMaxWidth().height(40.dp).clip(Tonearm.rowShape)
            .clickable(onClick = onToggle).padding(start = 4.dp, end = 4.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Title(title, size = 14.sp, weight = FontWeight.Medium, color = Tonearm.dim, modifier = Modifier.weight(1f))
        Box(
            Modifier.width(34.dp).height(20.dp).clip(Tonearm.barShape)
                .background(if (on) Tonearm.accent else Color(0x30FFFFFF)),
            contentAlignment = if (on) Alignment.CenterEnd else Alignment.CenterStart,
        ) {
            Box(Modifier.padding(horizontal = 3.dp).size(14.dp).clip(CircleShape).background(Color.White))
        }
    }
}

/** The code box: a pill like the desktop's field. */
@Composable
private fun CodeBox(value: String, onChange: (String) -> Unit, modifier: Modifier, onDone: () -> Unit) {
    var focused by remember { mutableStateOf(false) }
    Box(
        modifier.height(40.dp).clip(Tonearm.iconShape)
            .background(if (focused) Color(0x1CFFFFFF) else Color(0x10FFFFFF))
            .border(1.dp, if (focused) Color(0x40FFFFFF) else Color.Transparent, Tonearm.iconShape)
            .padding(horizontal = 18.dp),
        contentAlignment = Alignment.CenterStart,
    ) {
        if (value.isEmpty()) Dim("Party code or link", 14.sp)
        BasicTextField(
            rememberFieldText(value, onChange),
            Modifier.fillMaxWidth().onFocusChanged { focused = it.isFocused },
            lineLimits = androidx.compose.foundation.text.input.TextFieldLineLimits.SingleLine,
            textStyle = TextStyle(color = Tonearm.text, fontFamily = Tonearm.font, fontSize = 14.sp),
            cursorBrush = SolidColor(Tonearm.accent),
            keyboardOptions = KeyboardOptions(capitalization = KeyboardCapitalization.Characters, imeAction = ImeAction.Go),
            onKeyboardAction = { onDone() },
        )
    }
}

/**
 * Asked before joining a Party, as Spotify asks before joining a Jam: the
 * members' avatars, "Join Eli's Party?", and where to listen (the host's
 * speaker, or this phone), then Join and Not now. Nothing is joined until
 * Join. Backing out or tapping outside is Not now. Keep it like the
 * desktop's `party-ask` card in ui/app.slint.
 */
@Composable
fun PartyJoinSheet(look: PartyLook, busy: Boolean, onJoin: (here: Boolean, onError: (String) -> Unit) -> Unit, onCancel: () -> Unit) {
    // The host's speaker is the way it was before there was a choice.
    var here by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf("") }
    val host = look.host.ifBlank { "the host" }
    androidx.compose.ui.window.Dialog(onDismissRequest = { if (!busy) onCancel() }) {
        Column(
            Modifier.fillMaxWidth().clip(Tonearm.panelShape).background(Tonearm.raised)
                .border(1.dp, Tonearm.line, Tonearm.panelShape)
                .padding(20.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
        ) {
            // The host first. The others' names aren't known before joining,
            // so they show as plain circles.
            val faces = look.members.toInt().coerceIn(1, 4)
            Box(Modifier.width((faces * 28 + 16).dp).height(44.dp)) {
                for (i in 0 until faces) {
                    Box(Modifier.offset(x = (i * 28).dp)) {
                        if (i == 0 && look.host.isNotBlank()) PartyAvatar(look.host, 44.dp, ring = Tonearm.raised)
                        else Box(Modifier.size(44.dp).clip(CircleShape).background(Color(0xFF3A3A42)).border(2.dp, Tonearm.raised, CircleShape))
                    }
                }
            }
            Spacer(Modifier.height(14.dp))
            Text(
                if (look.host.isBlank()) "Join this Party?" else "Join ${host}'s Party?",
                color = Tonearm.text, fontFamily = Tonearm.font, fontWeight = FontWeight.Bold, fontSize = 20.sp,
                textAlign = androidx.compose.ui.text.style.TextAlign.Center,
            )
            Spacer(Modifier.height(16.dp))
            PartyListenRow(R.drawable.ic_party_headphones, "Play on this phone", "Choose if you're listening on your own", here) { here = true }
            Spacer(Modifier.height(8.dp))
            PartyListenRow(R.drawable.ic_party_speaker, "Play from ${host}'s speaker", "Choose if you're with $host", !here) { here = false }
            if (error.isNotEmpty()) {
                Spacer(Modifier.height(10.dp))
                Text(error, color = Color(0xFFFF8095), fontFamily = Tonearm.font, fontSize = 13.sp)
            }
            Spacer(Modifier.height(18.dp))
            val press = remember { MutableInteractionSource() }
            val pressed by press.collectIsPressedAsState()
            Box(
                Modifier.fillMaxWidth().height(46.dp).clip(Tonearm.iconShape)
                    .background(if (pressed) Tonearm.accent.copy(alpha = 0.8f) else Tonearm.accent)
                    .clickable(interactionSource = press, indication = null) {
                        if (!busy) { error = ""; onJoin(here) { error = it } }
                    },
                contentAlignment = Alignment.Center,
            ) {
                Text(if (busy) "Joining…" else "Join", color = Color.White, fontFamily = Tonearm.font, fontWeight = FontWeight.Bold, fontSize = 16.sp)
            }
            Box(
                Modifier.padding(top = 6.dp).height(44.dp).clip(Tonearm.iconShape)
                    .clickable { if (!busy) onCancel() }.padding(horizontal = 24.dp),
                contentAlignment = Alignment.Center,
            ) {
                Text("Not now", color = Tonearm.text, fontFamily = Tonearm.font, fontWeight = FontWeight.SemiBold, fontSize = 15.sp)
            }
        }
    }
}

/**
 * The Party button in the queue or Devices opens this: Start a Party, or Join
 * a Party with a code, a link or a QR scan. Styled as the join sheet (PartyJoinSheet),
 * which takes over once a code is found. Keep it like the desktop's.
 */
@Composable
fun PartyChooser(core: Core, ui: PartyUi) {
    val context = LocalContext.current
    fun close() { if (!ui.busy) { ui.chooser = false; ui.joining = false; ui.error = "" } }
    fun join(text: String) = ui.ask(core, text)
    androidx.compose.ui.window.Dialog(onDismissRequest = { close() }) {
        Column(
            Modifier.fillMaxWidth().clip(Tonearm.panelShape).background(Tonearm.raised)
                .border(1.dp, Tonearm.line, Tonearm.panelShape)
                .padding(20.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
        ) {
            Box(Modifier.size(52.dp).clip(CircleShape).background(Tonearm.accent.copy(alpha = 0.16f)), contentAlignment = Alignment.Center) {
                androidx.compose.foundation.Image(
                    androidx.compose.ui.res.painterResource(R.drawable.ic_button_party), null,
                    Modifier.size(28.dp), colorFilter = androidx.compose.ui.graphics.ColorFilter.tint(Tonearm.accent),
                )
            }
            Spacer(Modifier.height(14.dp))
            Text(
                if (ui.joining) "Join a Party" else "Party",
                color = Tonearm.text, fontFamily = Tonearm.font, fontWeight = FontWeight.Bold, fontSize = 20.sp,
            )
            Spacer(Modifier.height(6.dp))
            Text(
                if (ui.joining) "Type the code or paste the link a friend sent, or scan their QR code."
                else "Listen together. Everyone adds songs to the same queue.",
                color = Tonearm.dim, fontFamily = Tonearm.font, fontSize = 14.sp,
                textAlign = androidx.compose.ui.text.style.TextAlign.Center,
            )
            Spacer(Modifier.height(18.dp))
            if (!ui.joining) {
                PartyChoiceRow(R.drawable.ic_button_party, if (ui.busy) "Starting…" else "Start a Party", "Friends join with a code or link") {
                    if (ui.busy) return@PartyChoiceRow
                    ui.busy = true
                    ui.error = ""
                    ui.scope.launch {
                        try {
                            val name = myName(core, context)
                            val result = withContext(Dispatchers.IO) { runCatching { core.partyStart(name) } }
                            val failure = result.exceptionOrNull()
                            if (failure != null) ui.error = failure.message ?: "Couldn't start a Party"
                            else { ui.chooser = false; ui.refresh(core); ui.sheet = true }
                        } finally {
                            ui.busy = false
                        }
                    }
                }
                Spacer(Modifier.height(8.dp))
                PartyChoiceRow(R.drawable.ic_party_members, "Join a Party", "Use a code, a link or a QR code") {
                    if (!ui.busy) { ui.joining = true; ui.error = "" }
                }
            } else {
                CodeBox(ui.code, { ui.code = it }, Modifier.fillMaxWidth()) { join(ui.code) }
                Spacer(Modifier.height(8.dp))
                Box(
                    Modifier.fillMaxWidth().height(44.dp).clip(Tonearm.iconShape)
                        .background(Tonearm.hover).border(1.dp, Tonearm.line, Tonearm.iconShape)
                        .clickable {
                            // Google's scanner screen reads it; no camera permission here.
                            val options = GmsBarcodeScannerOptions.Builder().setBarcodeFormats(Barcode.FORMAT_QR_CODE).build()
                            GmsBarcodeScanning.getClient(context, options).startScan()
                                .addOnSuccessListener { barcode ->
                                    val found = core.partyCodeFrom(barcode.rawValue.orEmpty())
                                    if (found == null) ui.error = "That QR code isn't a Tonearm Party" else join(found)
                                }
                        },
                    contentAlignment = Alignment.Center,
                ) {
                    Text("Scan a QR code", color = Tonearm.text, fontFamily = Tonearm.font, fontWeight = FontWeight.SemiBold, fontSize = 15.sp)
                }
            }
            if (ui.error.isNotEmpty()) {
                Spacer(Modifier.height(10.dp))
                Text(ui.error, color = Color(0xFFFF8095), fontFamily = Tonearm.font, fontSize = 13.sp)
            }
            Spacer(Modifier.height(18.dp))
            if (ui.joining) {
                val press = remember { MutableInteractionSource() }
                val pressed by press.collectIsPressedAsState()
                val ready = ui.code.isNotBlank()
                Box(
                    Modifier.fillMaxWidth().height(46.dp).clip(Tonearm.iconShape)
                        .background((if (pressed) Tonearm.accent.copy(alpha = 0.8f) else Tonearm.accent).copy(alpha = if (ready) 1f else 0.4f))
                        .clickable(interactionSource = press, indication = null) { if (ready) join(ui.code) },
                    contentAlignment = Alignment.Center,
                ) {
                    Text(if (ui.busy) "Joining…" else "Join", color = Color.White, fontFamily = Tonearm.font, fontWeight = FontWeight.Bold, fontSize = 16.sp)
                }
            }
            Box(
                Modifier.padding(top = 6.dp).height(44.dp).clip(Tonearm.iconShape)
                    .clickable { if (ui.joining) { ui.joining = false; ui.error = "" } else close() }
                    .padding(horizontal = 24.dp),
                contentAlignment = Alignment.Center,
            ) {
                Text(if (ui.joining) "Back" else "Not now", color = Tonearm.text, fontFamily = Tonearm.font, fontWeight = FontWeight.SemiBold, fontSize = 15.sp)
            }
        }
    }
}

/** One of the chooser's two ways in: an icon, a title and a line under it,
 *  as the join sheet's rows, with an arrow for where it leads. */
@Composable
private fun PartyChoiceRow(icon: Int, title: String, subtitle: String, onPick: () -> Unit) {
    Row(
        Modifier.fillMaxWidth().clip(Tonearm.panelShape)
            .background(Tonearm.hover)
            .border(1.dp, Tonearm.line, Tonearm.panelShape)
            .clickable(onClick = onPick)
            .padding(horizontal = 14.dp, vertical = 12.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        androidx.compose.foundation.Image(
            androidx.compose.ui.res.painterResource(icon), null,
            Modifier.size(24.dp), colorFilter = androidx.compose.ui.graphics.ColorFilter.tint(Tonearm.text),
        )
        Column(Modifier.weight(1f).padding(horizontal = 12.dp)) {
            Text(title, color = Tonearm.text, fontFamily = Tonearm.font, fontWeight = FontWeight.SemiBold, fontSize = 15.sp)
            Text(subtitle, color = Tonearm.dim, fontFamily = Tonearm.font, fontSize = 12.sp)
        }
        Icon(Icons.right, role = IconRole.Small, tone = IconTone.Idle)
    }
}

/** One of the join sheet's two choices: an icon, a title and a line under
 *  it, and a radio circle. The one picked is in the accent colour. */
@Composable
private fun PartyListenRow(icon: Int, title: String, subtitle: String, selected: Boolean, onPick: () -> Unit) {
    val tint = if (selected) Tonearm.accent else Tonearm.text
    Row(
        Modifier.fillMaxWidth().clip(Tonearm.panelShape)
            .background(Tonearm.hover)
            .border(1.dp, if (selected) Tonearm.accent else Tonearm.line, Tonearm.panelShape)
            .clickable(onClick = onPick)
            .padding(horizontal = 14.dp, vertical = 12.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        androidx.compose.foundation.Image(
            androidx.compose.ui.res.painterResource(icon), null,
            Modifier.size(24.dp), colorFilter = androidx.compose.ui.graphics.ColorFilter.tint(tint),
        )
        Column(Modifier.weight(1f).padding(horizontal = 12.dp)) {
            Text(title, color = tint, fontFamily = Tonearm.font, fontWeight = FontWeight.SemiBold, fontSize = 15.sp)
            Text(subtitle, color = if (selected) Tonearm.accent.copy(alpha = 0.8f) else Tonearm.dim, fontFamily = Tonearm.font, fontSize = 12.sp)
        }
        Box(
            Modifier.size(22.dp).border(2.dp, if (selected) Tonearm.accent else Tonearm.faint, CircleShape),
            contentAlignment = Alignment.Center,
        ) {
            if (selected) Box(Modifier.size(10.dp).clip(CircleShape).background(Tonearm.accent))
        }
    }
}
