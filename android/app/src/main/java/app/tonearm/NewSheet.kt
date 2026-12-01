package app.tonearm

import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Text
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.input.KeyboardCapitalization
import uniffi.tonearm_android.PlaylistPrivacy
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.ColorFilter
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

/** What Library's New button offers, as YouTube Music's. `ready` is whether
 *  Tonearm can make it yet; the rest are greyed until it can. */
private class NewChoice(
    val title: String,
    val line: String,
    val ready: Boolean = false,
    val onPick: () -> Unit = {},
    val icon: @Composable () -> Unit,
)

/** The New sheet, rising from the bottom as the sleep timer's does.
 *  `onPlaylist` is told whether the playlist is collaborative. */
@Composable
fun NewSheet(signedIn: Boolean, onMix: () -> Unit = {}, onPlaylist: (Boolean) -> Unit) {
    val choices = listOf(
        NewChoice(
            "Playlist",
            if (signedIn) "Curate songs and videos" else "Sign in to YouTube Music first",
            ready = signedIn,
            onPick = { onPlaylist(false) },
        ) { Drawn(R.drawable.ic_new_playlist) },
        NewChoice(
            "Collaborative playlist",
            if (signedIn) "Create a playlist with friends" else "Sign in to YouTube Music first",
            ready = signedIn,
            onPick = { onPlaylist(true) },
        ) { Drawn(R.drawable.ic_new_collab) },
        NewChoice(
            "Mix",
            if (signedIn) "Pick artists and get a mix" else "Sign in to YouTube Music first",
            ready = signedIn,
            onPick = onMix,
        ) { Icon(Icons.radio, size = 26.sp) },
    )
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
        Title("New", size = 20.sp, weight = FontWeight.Bold, modifier = Modifier.padding(horizontal = 20.dp, vertical = 14.dp))
        choices.forEach { choice ->
            Row(
                Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 8.dp)
                    .clip(RoundedCornerShape(8.dp))
                    // A greyed row still takes the tap, so it doesn't fall
                    // through to the dimmed page and close the sheet.
                    .clickable(
                        interactionSource = remember { MutableInteractionSource() },
                        indication = if (choice.ready) androidx.compose.material3.ripple() else null,
                    ) { if (choice.ready) choice.onPick() }
                    .alpha(if (choice.ready) 1f else 0.38f)
                    .padding(horizontal = 12.dp, vertical = 10.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Box(Modifier.size(32.dp), contentAlignment = Alignment.Center) { choice.icon() }
                Column(Modifier.weight(1f).padding(start = 16.dp)) {
                    Title(choice.title, size = 16.sp, weight = FontWeight.Medium)
                    Dim(choice.line, 13.sp)
                }
            }
        }
    }
}

@Composable
private fun Drawn(icon: Int) {
    Image(painterResource(icon), null, Modifier.size(26.dp), colorFilter = ColorFilter.tint(Tonearm.text))
}

/** Who may see a playlist, in YouTube Music's words. */
internal class Visibility(val value: PlaylistPrivacy, val title: String, val line: String, val icon: Int)

internal val VISIBILITIES = listOf(
    Visibility(PlaylistPrivacy.PUBLIC, "Public", "Anyone can search for and view", R.drawable.ic_visibility_public),
    Visibility(PlaylistPrivacy.UNLISTED, "Unlisted", "Anyone with the link can view", R.drawable.ic_visibility_unlisted),
    Visibility(PlaylistPrivacy.PRIVATE, "Private", "Only you can view", R.drawable.ic_visibility_private),
)

internal val FIELD_SHAPE = RoundedCornerShape(10.dp)
internal val WRONG = Color(0xFFFF8095)

/**
 * A new playlist, as YouTube Music asks for one: its title, who may see it,
 * and Collaborate (on from the start for New > Collaborative playlist). A
 * collaborative playlist can't be private: the visibility turns red and
 * says so, the switch goes, and Create waits, as on YouTube Music.
 */
@Composable
fun NewPlaylistDialog(
    collaborative: Boolean = false,
    onDismiss: () -> Unit,
    onCreate: (String, PlaylistPrivacy, Boolean) -> Unit,
) {
    var name by remember { mutableStateOf("") }
    var visibility by remember { mutableStateOf(VISIBILITIES.first()) }
    var choosing by remember { mutableStateOf(false) }
    var collaborate by remember { mutableStateOf(collaborative) }
    val refused = collaborate && visibility.value == PlaylistPrivacy.PRIVATE
    androidx.compose.ui.window.Dialog(onDismissRequest = onDismiss) {
        val focus = LocalFocusManager.current
        Column(
            Modifier.fillMaxWidth().clip(RoundedCornerShape(Tonearm.panel)).background(Tonearm.raised)
                .border(1.dp, Tonearm.line, RoundedCornerShape(Tonearm.panel))
                .verticalScroll(rememberScrollState())
                .padding(20.dp),
        ) {
            Title("New playlist", size = 20.sp, weight = FontWeight.Bold)
            Spacer(Modifier.height(18.dp))
            TitleField(name) { name = it }
            PickerField("Visibility", visibility.title, wrong = refused) {
                focus.clearFocus()
                choosing = true
            }
            // Collaborate, or in its place while it refuses Private, why.
            // Both take the same room, so the buttons don't move.
            Box(Modifier.fillMaxWidth().height(56.dp), contentAlignment = Alignment.CenterStart) {
                if (refused) {
                    Text(
                        uniffi.tonearm_android.privateRefused(), color = WRONG, fontFamily = Tonearm.font,
                        fontSize = 12.sp, modifier = Modifier.padding(start = 2.dp),
                    )
                } else {
                    Row(
                        Modifier.fillMaxSize().clip(FIELD_SHAPE).clickable { collaborate = !collaborate }
                            .padding(horizontal = 14.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Title("Collaborate", size = 16.sp, weight = FontWeight.Normal, modifier = Modifier.weight(1f))
                        ToggleSwitch(collaborate) { collaborate = it }
                    }
                }
            }
            Spacer(Modifier.height(10.dp))
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.End)) {
                PillButton("Cancel", onClick = onDismiss)
                val ready = name.isNotBlank() && !refused
                PillButton("Create", primary = true, modifier = Modifier.alpha(if (ready) 1f else 0.4f)) {
                    if (ready) onCreate(name.trim(), visibility.value, collaborate)
                }
            }
        }
        if (choosing) {
            VisibilitySheet(visibility, onDismiss = { choosing = false }) {
                visibility = it
                choosing = false
            }
        }
    }
}

/** A box that opens a choice: its label, what is chosen, and a down arrow;
 *  red while the choice is refused. */
@Composable
internal fun PickerField(label: String, value: String, wrong: Boolean = false, onClick: () -> Unit) {
    Row(
        Modifier.fillMaxWidth().height(60.dp).clip(FIELD_SHAPE)
            .border(1.dp, if (wrong) WRONG else Color(0x33FFFFFF), FIELD_SHAPE)
            .clickable(onClick = onClick)
            .padding(horizontal = 14.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Column(Modifier.weight(1f)) {
            Dim(label, 12.sp)
            Title(value, size = 16.sp, weight = FontWeight.Normal)
        }
        Icon(Icons.down, size = 20.sp)
    }
}

/** The title's box, focused as the dialog opens. */
@Composable
private fun TitleField(value: String, onChange: (String) -> Unit) {
    val requester = remember { FocusRequester() }
    LaunchedEffect(Unit) { requester.requestFocus() }
    TextBox("Title", "Choose a title", value, required = true, modifier = Modifier.focusRequester(requester), onChange = onChange)
}

/** A text box: its label inside once there is something to label, and,
 *  when `required`, red, saying why, when it is left empty. Grows to a few
 *  lines unless `singleLine`. */
@Composable
internal fun TextBox(
    label: String,
    placeholder: String,
    value: String,
    required: Boolean = false,
    singleLine: Boolean = true,
    modifier: Modifier = Modifier,
    onChange: (String) -> Unit,
) {
    var focused by remember { mutableStateOf(false) }
    // Only once it has been left: not as the dialog opens.
    var visited by remember { mutableStateOf(false) }
    val wrong = required && visited && !focused && value.isBlank()
    BasicTextField(
        value = value,
        onValueChange = onChange,
        singleLine = singleLine,
        maxLines = if (singleLine) 1 else 4,
        textStyle = TextStyle(color = Tonearm.text, fontFamily = Tonearm.font, fontSize = 16.sp),
        cursorBrush = SolidColor(Tonearm.text),
        keyboardOptions = KeyboardOptions(capitalization = KeyboardCapitalization.Sentences),
        modifier = modifier.fillMaxWidth().onFocusChanged {
            if (it.isFocused) visited = true
            focused = it.isFocused
        },
        decorationBox = { field ->
            Column(
                Modifier.fillMaxWidth().heightIn(min = 60.dp)
                    .border(
                        if (focused) 2.dp else 1.dp,
                        if (wrong) WRONG else if (focused) Tonearm.text else Color(0x33FFFFFF),
                        FIELD_SHAPE,
                    )
                    .padding(horizontal = 14.dp, vertical = 9.dp),
                verticalArrangement = Arrangement.Center,
            ) {
                val labelled = focused || value.isNotEmpty()
                if (labelled) Dim(label, 12.sp)
                Box {
                    if (!labelled) Dim(placeholder, 16.sp)
                    // Kept in place while unlabelled, to take the focus.
                    field()
                }
            }
        },
    )
    // Keeps its room, so nothing under it moves when it speaks.
    Box(Modifier.fillMaxWidth().height(if (required) 26.dp else 14.dp).padding(start = 2.dp), contentAlignment = Alignment.CenterStart) {
        if (wrong) Text("A title is required", color = WRONG, fontFamily = Tonearm.font, fontSize = 12.sp)
    }
}

/** "Set visibility", rising over the dialog. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun VisibilitySheet(picked: Visibility, onDismiss: () -> Unit, onPick: (Visibility) -> Unit) {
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
        Title("Set visibility", size = 20.sp, weight = FontWeight.Bold, modifier = Modifier.padding(horizontal = 20.dp, vertical = 14.dp))
        Box(Modifier.fillMaxWidth().height(1.dp).background(Tonearm.line))
        Column(Modifier.padding(vertical = 8.dp)) {
            VISIBILITIES.forEach { choice ->
                Row(
                    Modifier.fillMaxWidth().clickable { onPick(choice) }.padding(horizontal = 20.dp, vertical = 12.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Drawn(choice.icon)
                    Column(Modifier.weight(1f).padding(horizontal = 20.dp)) {
                        Title(choice.title, size = 16.sp, weight = FontWeight.Medium)
                        Dim(choice.line, 13.sp)
                    }
                    // Keeps its room on the rows not picked.
                    Box(Modifier.size(26.dp)) { if (choice === picked) Drawn(R.drawable.ic_check) }
                }
            }
        }
    }
}
