package app.tonearm

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.Text
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.rotate
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import uniffi.tonearm_android.CollabInvite
import uniffi.tonearm_android.CollabPanel
import uniffi.tonearm_android.Tonearm as Core

/** A collaborative playlist's Collaborate sheet, while open. */
data class CollabRequest(val playlistId: String, val title: String)

/** An invite or plain playlist link that opened the app or was shared to
 *  it, until the screen has looked at it. */
object InviteLinks {
    var pending by mutableStateOf<String?>(null)
}

/** Bumped when a collaborative playlist's settings or voting change, so
 *  an open playlist page loads again and shows it. */
object CollabChanges {
    var count by mutableIntStateOf(0)
}

/**
 * Collaborate, as YouTube Music's: "Collaborate" and "Allow new
 * collaborators" switches, Invite collaborators (copies the link and offers
 * to share it), and the members with their menus. Turning Collaborate off
 * asks first. Every change runs the server's own command, then shows the
 * sheet as it now is.
 */
@Composable
fun CollabSheet(
    request: CollabRequest,
    core: Core,
    onToast: (String) -> Unit,
    onOpen: (String, String) -> Unit,
    onChanged: () -> Unit,
) {
    val scope = rememberCoroutineScope()
    val context = LocalContext.current
    var panel by remember(request) { mutableStateOf<CollabPanel?>(null) }
    var busy by remember(request) { mutableStateOf(true) }
    var confirming by remember(request) { mutableStateOf(false) }
    var failed by remember(request) { mutableStateOf<String?>(null) }
    LaunchedEffect(request) {
        try {
            panel = withContext(Dispatchers.IO) { core.collabPanel(request.playlistId) }
        } catch (e: kotlinx.coroutines.CancellationException) {
            throw e
        } catch (e: Exception) {
            failed = e.message ?: "Couldn't load the collaboration settings"
        }
        busy = false
    }
    // Runs a change, then shows the sheet and the page as they now are.
    fun change(call: () -> CollabPanel) {
        busy = true
        scope.launch {
            try {
                panel = withContext(Dispatchers.IO) { call() }
            } catch (e: kotlinx.coroutines.CancellationException) {
                throw e
            } catch (e: Exception) {
                onToast(e.message ?: "That didn't work")
            }
            PageCache.forgetPlaylist(request.playlistId)
            CollabChanges.count++
            onChanged()
            busy = false
        }
    }
    Column(
        Modifier
            .fillMaxWidth()
            .clip(RoundedCornerShape(topStart = Tonearm.panel, topEnd = Tonearm.panel))
            .background(Tonearm.raised)
            .navigationBarsPadding()
            .padding(top = 10.dp, bottom = 12.dp),
    ) {
        Box(
            Modifier.align(Alignment.CenterHorizontally).size(width = 36.dp, height = 4.dp)
                .clip(RoundedCornerShape(2.dp)).background(Tonearm.line),
        )
        Title("Collaborate", size = 20.sp, weight = FontWeight.Bold, modifier = Modifier.padding(horizontal = 20.dp, vertical = 14.dp))
        val shown = panel
        // Keeps a steady height while it loads, so nothing jumps when it fills.
        Column(Modifier.fillMaxWidth().heightIn(min = 260.dp, max = 560.dp).verticalScroll(rememberScrollState())) {
            when {
                failed != null && shown == null -> Box(Modifier.fillMaxWidth().height(200.dp), contentAlignment = Alignment.Center) {
                    Dim(failed!!, 15.sp, lines = 3, modifier = Modifier.padding(horizontal = 24.dp))
                }
                shown == null -> Loading(Modifier.fillMaxWidth().height(200.dp))
                else -> {
                    SwitchRow(shown.collaborate.title, shown.collaborate.line, shown.collaborate.on, enabled = !busy) { on ->
                        if (!on && shown.turnOff != null) confirming = true
                        else change { core.collabSwitch(0u, on) }
                    }
                    // Only matters while people can collaborate.
                    SwitchRow(
                        shown.allowNew.title, shown.allowNew.line, shown.allowNew.on,
                        enabled = !busy && shown.collaborate.on,
                    ) { on -> change { core.collabSwitch(1u, on) } }
                    val link = shown.inviteLink
                    Row(
                        Modifier.fillMaxWidth().padding(horizontal = 20.dp, vertical = 12.dp),
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        PillButton(
                            "Copy invite link", primary = true,
                            modifier = Modifier.alpha(if (link != null && shown.collaborate.on) 1f else 0.4f),
                        ) {
                            if (link != null && shown.collaborate.on) {
                                val clipboard = context.getSystemService(android.content.ClipboardManager::class.java)
                                clipboard?.setPrimaryClip(android.content.ClipData.newPlainText("Invite link", link))
                                // Android 13 on says "Copied" itself.
                                if (android.os.Build.VERSION.SDK_INT < 33) onToast("Invite link copied")
                            }
                        }
                        PillButton("Share", modifier = Modifier.alpha(if (link != null && shown.collaborate.on) 1f else 0.4f)) {
                            if (link != null && shown.collaborate.on) {
                                // YouTube Music's own words with the link.
                                val text = "Let's make a playlist together. Join to add songs: ${request.title} $link"
                                val send = android.content.Intent(android.content.Intent.ACTION_SEND)
                                    .setType("text/plain").putExtra(android.content.Intent.EXTRA_TEXT, text)
                                context.startActivity(android.content.Intent.createChooser(send, "Invite collaborators"))
                            }
                        }
                    }
                    Box(Modifier.fillMaxWidth().padding(top = 6.dp).height(1.dp).background(Tonearm.line))
                    Title("Collaborators", size = 16.sp, weight = FontWeight.Bold,
                        modifier = Modifier.padding(start = 20.dp, end = 20.dp, top = 14.dp, bottom = 6.dp))
                    shown.members.forEachIndexed { index, member ->
                        MemberRow(
                            member,
                            onOpen = { member.channelId?.let { onOpen(it, member.name) } },
                            onAction = { action -> change { core.collabMemberAction(index.toUInt(), action.toUInt()) } },
                        )
                    }
                }
            }
        }
    }
    val confirm = panel?.turnOff
    if (confirming && confirm != null) {
        ConfirmDialog(
            title = confirm.title.ifEmpty { "Turn off collaboration?" },
            text = confirm.text,
            confirm = confirm.button.ifEmpty { "Turn off" },
            onDismiss = { confirming = false },
        ) {
            confirming = false
            change { core.collabTurnOff() }
        }
    }
}

/** Settings' own switch row; faded and still while it can't be changed. */
@Composable
private fun SwitchRow(title: String, line: String, on: Boolean, enabled: Boolean, onChange: (Boolean) -> Unit) {
    SwitchSetting(
        title, on,
        // The settings rows' own padding is none: a settings card gives it.
        // Here the sheet's 20 on each side, as its title and buttons.
        modifier = Modifier.padding(horizontal = 20.dp).alpha(if (enabled) 1f else 0.4f),
        subtitle = line.ifEmpty { null },
    ) { if (enabled) onChange(it) }
}

@Composable
private fun MemberRow(member: uniffi.tonearm_android.CollabMember, onOpen: () -> Unit, onAction: (Int) -> Unit) {
    var menu by remember(member) { mutableStateOf(false) }
    Row(
        Modifier.fillMaxWidth().clickable(enabled = member.channelId != null, onClick = onOpen)
            .padding(start = 20.dp, end = 8.dp, top = 8.dp, bottom = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Art(member.avatar, 40.dp, CircleShape)
        Column(Modifier.weight(1f).padding(start = 14.dp)) {
            Title(member.name, size = 16.sp, weight = FontWeight.Medium)
            if (member.role.isNotEmpty()) Dim(member.role, 13.sp)
        }
        // Its menu: what the server offers for this member (Remove, say).
        // A row with nothing to offer keeps the room, so names line up.
        Box(Modifier.size(44.dp), contentAlignment = Alignment.Center) {
            if (member.actions.isNotEmpty()) {
                Box(Modifier.matchParentSize().clip(Tonearm.iconShape).clickable { menu = true }, contentAlignment = Alignment.Center) { // round: the dots menu
                    Icon(Icons.dots, size = 20.sp, color = Tonearm.dim, filled = true, modifier = Modifier.rotate(90f))
                }
                DropdownMenu(menu, onDismissRequest = { menu = false }, containerColor = Tonearm.island) {
                    member.actions.forEachIndexed { index, title ->
                        DropdownMenuItem(
                            text = { Text(title, color = Tonearm.text, fontFamily = Tonearm.font, fontSize = 15.sp) },
                            onClick = {
                                menu = false
                                onAction(index)
                            },
                        )
                    }
                }
            }
        }
    }
}

/**
 * "Collaborate on <title>": an invite from a link, as YouTube Music asks,
 * with the owner's avatar, the invite's words, Join and Decline.
 */
@Composable
fun InviteDialog(invite: CollabInvite, busy: Boolean, onDecline: () -> Unit, onJoin: () -> Unit) {
    androidx.compose.ui.window.Dialog(onDismissRequest = onDecline) {
        Column(
            Modifier.fillMaxWidth().clip(RoundedCornerShape(Tonearm.panel)).background(Tonearm.raised)
                .border(1.dp, Tonearm.line, RoundedCornerShape(Tonearm.panel))
                .padding(24.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
        ) {
            invite.avatar?.let { Art(it, 64.dp, CircleShape) }
            Spacer(Modifier.height(16.dp))
            Text(
                invite.headline, color = Tonearm.text, fontFamily = Tonearm.font, fontWeight = FontWeight.Bold,
                fontSize = 20.sp, textAlign = TextAlign.Center,
            )
            Spacer(Modifier.height(8.dp))
            Text(invite.message, color = Tonearm.dim, fontFamily = Tonearm.font, fontSize = 15.sp, textAlign = TextAlign.Center)
            Spacer(Modifier.height(22.dp))
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.CenterHorizontally)) {
                PillButton(invite.declineLabel, onClick = onDecline)
                // Stays in place while joining, faded, so nothing moves.
                PillButton(
                    invite.joinLabel, primary = true,
                    modifier = Modifier.alpha(if (busy || !invite.canJoin) 0.4f else 1f),
                ) { if (!busy && invite.canJoin) onJoin() }
            }
        }
    }
}
