package app.tonearm

import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.ColorFilter
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import uniffi.tonearm_android.StealthView
import uniffi.tonearm_android.Tonearm as Core

/**
 * Stealth mode as the screens show it (the core's `stealth`): read again
 * each second by the app's loop, and straight after a change here.
 */
object Stealth {
    var view by mutableStateOf<StealthView?>(null)
        private set

    fun refresh(core: Core) {
        view = runCatching { core.stealth() }.getOrNull()
    }

    fun set(core: Core, on: Boolean) {
        core.setStealth(on)
        refresh(core)
    }
}

/** The profile sidebar, opened from the header's picture and drawn by App
 *  over everything (`SidePanel`). */
object Sidebar {
    val panel = SidePanelState()
}

/**
 * The header's right end on Home, Explore and Library: the account's
 * picture, which opens the sidebar. A dot on it while a friend request
 * waits, and the stealth ghost while stealth mode is on, so neither is
 * hidden behind it.
 */
@Composable
fun HeaderButtons(core: Core) {
    val friends = rememberFriends(core)
    val you = rememberYou(core, friends)
    Box(
        Modifier.size(44.dp).clip(Tonearm.iconShape).clickable {
            Stealth.refresh(core)
            Sidebar.panel.open = true
        },
        contentAlignment = Alignment.Center,
    ) {
        AccountPhoto(you, 32.dp, Tonearm.iconShape)
        if (friends?.requests?.isNotEmpty() == true) {
            Box(Modifier.align(Alignment.TopEnd).padding(top = 4.dp, end = 4.dp).size(10.dp).clip(CircleShape).background(Tonearm.accent))
        }
        if (Stealth.view?.on == true) {
            Box(
                Modifier.align(Alignment.BottomEnd).padding(bottom = 2.dp, end = 2.dp).size(18.dp).clip(CircleShape).background(Tonearm.bg),
                contentAlignment = Alignment.Center,
            ) {
                Image(painterResource(R.drawable.ic_stealth), "Stealth mode on", Modifier.size(14.dp), colorFilter = ColorFilter.tint(Tonearm.accent))
            }
        }
    }
}

/**
 * The sidebar's contents, as Spotify's: who is signed in with View
 * profile, then Friends, Settings and the Stealth mode switch (a tap
 * anywhere on its row flips it). Its full settings are in Settings.
 */
@Composable
fun SidebarContent(
    core: Core,
    onProfile: () -> Unit,
    onFriends: () -> Unit,
    onSettings: () -> Unit,
    onToast: (String) -> Unit,
) {
    val friends = rememberFriends(core)
    val you = rememberYou(core, friends)
    // Signed in to Tonearm, whether or not its profile could be loaded.
    val hasTonearm = remember(Prefs.version) { core.tonearmAccount() != null }
    // The friends couldn't be loaded, as offline: kept while it tries again,
    // when the note is empty, so the line doesn't come and go.
    var failed by remember { mutableStateOf(false) }
    LaunchedEffect(friends) {
        if (friends?.state != 1u) failed = false else if (friends.note.isNotEmpty()) failed = true
    }
    val stealth = Stealth.view
    val haptics = LocalHapticFeedback.current
    val flip = {
        val to = stealth?.on != true
        haptics.performHapticFeedback(if (to) HapticFeedbackType.ToggleOn else HapticFeedbackType.ToggleOff)
        Stealth.set(core, to)
        onToast(if (to) "Stealth mode on" else "Stealth mode off")
    }
    // Plain rows straight on the panel, no boxes: the profile, Settings and
    // Stealth mode, then what friends are playing under a Friends heading.
    Column(
        Modifier.fillMaxSize().statusBarsPadding().navigationBarsPadding()
            .verticalScroll(rememberScrollState()).padding(vertical = 16.dp),
    ) {
        Row(
            Modifier.fillMaxWidth().clickable(onClick = onProfile).padding(horizontal = 22.dp, vertical = 12.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            AccountPhoto(you, 48.dp)
            Column(Modifier.weight(1f).padding(start = 14.dp)) {
                val signedIn = you as? AccountState.SignedIn
                Title(signedIn?.account?.name?.ifEmpty { null } ?: "Your profile", size = 18.sp, weight = FontWeight.Bold)
                Dim(if (you is AccountState.SignedOut && !hasTonearm) "Sign in" else "View profile", 13.sp)
            }
        }
        Spacer(Modifier.height(6.dp))
        MenuEntry(Icons.settings, "Settings", onSettings)
        MenuEntry(
            label = "Stealth mode",
            onClick = flip,
            subtitle = if (stealth?.on == true) stealth.line else "",
            trailing = { ToggleSwitch(stealth?.on == true) { flip() } },
        ) {
            Image(
                painterResource(R.drawable.ic_stealth), null, Modifier.size(22.dp),
                colorFilter = ColorFilter.tint(if (stealth?.on == true) Tonearm.accent else Tonearm.dim),
            )
        }
        val requests = friends?.requests?.size ?: 0
        Row(
            Modifier.fillMaxWidth().clickable(onClick = onFriends).padding(start = 22.dp, end = 22.dp, top = 22.dp, bottom = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Title("Friends", size = 20.sp, weight = FontWeight.ExtraBold, modifier = Modifier.weight(1f))
            Dim(
                when (requests) {
                    0 -> "See all"
                    1 -> "1 request • See all"
                    else -> "$requests requests • See all"
                },
                13.sp,
            )
        }
        val lines = friends?.friends.orEmpty()
        when {
            friends?.state == 0u -> SidebarNote("Sign in to Tonearm to see what your friends are playing.")
            failed -> SidebarNote("Couldn't load your friends. Tonearm keeps trying.")
            // Not fetched yet: rows shaped like the friends to come.
            lines.isEmpty() && (friends == null || friends.state == 1u) -> repeat(4) { FriendSkeleton(it) }
            lines.isEmpty() -> SidebarNote("Add friends to see what they're playing.")
            else -> lines.take(8).forEach { friend ->
                Row(
                    Modifier.fillMaxWidth().clickable(onClick = onFriends).padding(horizontal = 22.dp, vertical = 9.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Face(friend.person, 44.dp)
                    Column(Modifier.weight(1f).padding(start = 12.dp)) {
                        Title(friend.person.name, size = 15.sp)
                        Dim(
                            when {
                                friend.title.isEmpty() -> "Nothing played lately"
                                friend.artist.isEmpty() -> friend.title
                                else -> "${friend.title} • ${friend.artist}"
                            },
                            13.sp,
                        )
                    }
                    if (friend.playing) PlayingBars(false, Tonearm.accent, height = 12.dp)
                    else if (friend.title.isNotEmpty()) Dim(friend.ago, 12.sp, modifier = Modifier.padding(start = 8.dp))
                }
            }
        }
    }
}

/** A friend row while the list loads: the face, name and song as bones, the
 *  same size as the row, so nothing moves when the friends come in. */
@Composable
private fun FriendSkeleton(seed: Int) {
    Row(
        Modifier.fillMaxWidth().padding(horizontal = 22.dp, vertical = 9.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Bone(Modifier.size(44.dp).outlined(CircleShape), CircleShape, appearAfterMs = 150)
        Column(Modifier.weight(1f).padding(start = 12.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Bone(Modifier.width((90 + 24 * (seed % 3)).dp).height(13.dp), appearAfterMs = 150)
            Bone(Modifier.fillMaxWidth(0.55f + 0.1f * (seed % 4)).height(11.dp), appearAfterMs = 150)
        }
    }
}

@Composable
private fun SidebarNote(text: String) =
    Dim(text, 13.sp, lines = 3, modifier = Modifier.padding(horizontal = 22.dp, vertical = 6.dp))
