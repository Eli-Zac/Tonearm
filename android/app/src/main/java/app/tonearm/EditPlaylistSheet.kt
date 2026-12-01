package app.tonearm

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Text
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import uniffi.tonearm_android.Header
import uniffi.tonearm_android.PlaylistPrivacy

/** What Edit playlist's Save changes: only what differs from the page,
 *  None for the rest. `title` is the title as it now is, for the toast. */
data class PlaylistEdit(
    val playlistId: String,
    val title: String,
    val newTitle: String?,
    val description: String?,
    val privacy: PlaylistPrivacy?,
    val vote: UByte?,
)

/**
 * Edit playlist, as the desktop's: the title, description and visibility,
 * who may vote (on a collaborative playlist only), Collaborate, and Delete,
 * asked first. A collaborative playlist can't be made private: the
 * visibility turns red and says so, and Save waits, as on YouTube Music.
 * Save hands over only what changed.
 */
@Composable
fun EditPlaylistSheet(
    header: Header,
    onCollaborate: () -> Unit,
    onCancel: () -> Unit,
    onDelete: () -> Unit,
    onSave: (PlaylistEdit) -> Unit,
) {
    val playlistId = header.playlistId ?: return
    val focus = LocalFocusManager.current
    // A collaborative playlist shows its members in place of the owner's
    // name. YouTube sends a voting choice for any playlist of the user's,
    // but voting means something only on a collaborative one.
    val collaborative = header.members.isNotEmpty()
    val startVote = header.votePermission.takeIf { collaborative }
    val startPrivacy = header.privacy?.toInt()?.coerceIn(0, 2)
    var title by remember(header) { mutableStateOf(header.title) }
    var description by remember(header) { mutableStateOf(header.about) }
    var visibility by remember(header) { mutableStateOf(VISIBILITIES[startPrivacy ?: 0]) }
    var vote by remember(header) { mutableStateOf(startVote) }
    var choosingVisibility by remember(header) { mutableStateOf(false) }
    var choosingVote by remember(header) { mutableStateOf(false) }
    var deleting by remember(header) { mutableStateOf(false) }
    val private = visibility.value == PlaylistPrivacy.PRIVATE
    val refused = collaborative && private
    val ready = title.isNotBlank() && !refused
    val choices = remember { uniffi.tonearm_android.voteChoices() }
    fun save() {
        if (!ready) return
        val shown = title.trim()
        val about = description.trim()
        val privacy = VISIBILITIES.indexOf(visibility)
        onSave(
            PlaylistEdit(
                playlistId,
                shown,
                newTitle = shown.takeIf { it != header.title },
                description = about.takeIf { it != header.about },
                privacy = visibility.value.takeIf { privacy != startPrivacy },
                vote = vote?.takeIf { it != startVote },
            ),
        )
    }
    Column(
        Modifier
            .fillMaxWidth()
            .clip(RoundedCornerShape(topStart = Tonearm.panel, topEnd = Tonearm.panel))
            .background(Tonearm.raised)
            .navigationBarsPadding()
            .imePadding()
            .padding(top = 10.dp, bottom = 12.dp),
    ) {
        Box(
            Modifier.align(Alignment.CenterHorizontally).size(width = 36.dp, height = 4.dp)
                .clip(RoundedCornerShape(2.dp)).background(Tonearm.line),
        )
        Title("Edit playlist", size = 20.sp, weight = FontWeight.Bold, modifier = Modifier.padding(horizontal = 20.dp, vertical = 14.dp))
        Column(Modifier.fillMaxWidth().heightIn(max = 600.dp).verticalScroll(rememberScrollState()).padding(horizontal = 20.dp)) {
            TextBox("Title", "Choose a title", title, required = true) { title = it }
            TextBox("Description", "Description", description, singleLine = false) { description = it }
            PickerField("Visibility", visibility.title, wrong = refused) {
                focus.clearFocus()
                choosingVisibility = true
            }
            // Why Save waits, or a gap of the same height, so nothing moves.
            Box(Modifier.fillMaxWidth().height(if (refused) 30.dp else 14.dp).padding(start = 2.dp), contentAlignment = Alignment.CenterStart) {
                if (refused) {
                    Text(uniffi.tonearm_android.privateRefused(), color = WRONG, fontFamily = Tonearm.font, fontSize = 12.sp)
                }
            }
            vote?.let { now ->
                PickerField("Voting", choices.firstOrNull { it.value == now }?.name ?: "") {
                    focus.clearFocus()
                    choosingVote = true
                }
                Spacer(Modifier.height(14.dp))
            }
            if (header.collaborationSettings) {
                Row(
                    Modifier.fillMaxWidth().clip(FIELD_SHAPE).clickable {
                        focus.clearFocus()
                        onCollaborate()
                    }.padding(horizontal = 14.dp, vertical = 10.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Column(Modifier.weight(1f)) {
                        Title("Collaborate", size = 16.sp, weight = FontWeight.Medium)
                        // Private can't be collaborative: this says so
                        // before the Collaborate sheet does.
                        Dim(
                            if (private && !collaborative) uniffi.tonearm_android.privateRefused()
                            else "Invite people and choose who can add songs",
                            13.sp,
                        )
                    }
                    Icon(Icons.open, size = 20.sp, color = Tonearm.dim)
                }
            }
            Spacer(Modifier.height(14.dp))
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
                PillButton("Delete", danger = true) {
                    focus.clearFocus()
                    deleting = true
                }
                Spacer(Modifier.weight(1f))
                PillButton("Cancel", onClick = onCancel)
                PillButton("Save", primary = true, modifier = Modifier.alpha(if (ready) 1f else 0.4f)) { save() }
            }
        }
    }
    if (choosingVisibility) {
        VisibilitySheet(visibility, onDismiss = { choosingVisibility = false }) {
            visibility = it
            choosingVisibility = false
        }
    }
    if (choosingVote) {
        VotingSheet(choices, vote, onDismiss = { choosingVote = false }) {
            vote = it
            choosingVote = false
        }
    }
    if (deleting) {
        ConfirmDialog(
            title = "Delete ${header.title}?",
            text = "It will be gone from YouTube Music. This can't be undone.",
            confirm = "Delete",
            danger = true,
            onDismiss = { deleting = false },
        ) {
            deleting = false
            onDelete()
        }
    }
}

/** "Voting", rising over the sheet as Set visibility does: each choice
 *  with its line, the one set checked. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun VotingSheet(
    choices: List<uniffi.tonearm_android.VoteChoice>,
    picked: UByte?,
    onDismiss: () -> Unit,
    onPick: (UByte) -> Unit,
) {
    ModalBottomSheet(
        onDismissRequest = onDismiss,
        containerColor = Tonearm.raised,
        shape = RoundedCornerShape(topStart = Tonearm.panel, topEnd = Tonearm.panel),
        dragHandle = {
            Box(
                Modifier.padding(top = 10.dp).size(width = 36.dp, height = 4.dp)
                    .clip(RoundedCornerShape(2.dp)).background(Color(0x33FFFFFF)),
            )
        },
    ) {
        Title("Voting", size = 20.sp, weight = FontWeight.Bold, modifier = Modifier.padding(horizontal = 20.dp, vertical = 14.dp))
        Box(Modifier.fillMaxWidth().height(1.dp).background(Tonearm.line))
        Column(Modifier.padding(vertical = 8.dp)) {
            choices.forEach { choice ->
                Row(
                    Modifier.fillMaxWidth().clickable { onPick(choice.value) }.padding(horizontal = 20.dp, vertical = 12.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Column(Modifier.weight(1f).padding(end = 20.dp)) {
                        Title(choice.name, size = 16.sp, weight = FontWeight.Medium)
                        Dim(choice.line, 13.sp)
                    }
                    Box(Modifier.size(26.dp)) {
                        if (choice.value == picked) {
                            androidx.compose.foundation.Image(
                                androidx.compose.ui.res.painterResource(R.drawable.ic_check), null, Modifier.size(26.dp),
                                colorFilter = androidx.compose.ui.graphics.ColorFilter.tint(Tonearm.text),
                            )
                        }
                    }
                }
            }
        }
    }
}
