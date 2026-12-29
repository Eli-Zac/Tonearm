package app.tonearm

import android.content.Intent
import android.net.Uri
import androidx.annotation.DrawableRes
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.core.animateDpAsState
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.tween
import androidx.compose.foundation.Canvas
import androidx.compose.animation.core.Animatable
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.awaitHorizontalTouchSlopOrCancellation
import androidx.compose.foundation.gestures.horizontalDrag
import androidx.compose.foundation.Image
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.text.style.TextAlign
import kotlin.math.roundToInt
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.interaction.collectIsPressedAsState
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.verticalScroll
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.layout.Layout
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.foundation.relocation.bringIntoViewRequester
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ColorFilter
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.Constraints
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.DpOffset
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.window.Dialog
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import uniffi.tonearm_android.Account
import uniffi.tonearm_android.Choices
import uniffi.tonearm_android.ConnectedAssistant
import uniffi.tonearm_android.Connections
import uniffi.tonearm_android.FriendsView
import uniffi.tonearm_android.Tonearm as Core
import uniffi.tonearm_android.equaliserView
import uniffi.tonearm_android.waitingLine
import uniffi.tonearm_android.waitingPlays

// The desktop's settings pages (settings-page in ui/app.slint): the same
// sections, wording and cards. Keep the two alike.

/** Settings changed: what reads them (Now Playing's lyrics and cover)
 *  reads them again. */
object Prefs {
    var version by mutableIntStateOf(0)
        private set
    fun changed() { version++ }

    /** Brings the shared settings in step with the Tonearm account a moment
     *  from now (so a change just made is saved first), and redraws what
     *  they changed. Does nothing signed out. */
    fun syncSoon(core: Core, wait: Long = 1500) {
        scope.launch {
            delay(wait)
            val keys = runCatching { core.syncSettings() }.getOrDefault(emptyList())
            if (keys.isNotEmpty()) {
                withContext(Dispatchers.Main) {
                    changed()
                    Season.refresh(core)
                    MixSaves.afterSync(keys)
                    if (QuickAccess.syncedIn(keys)) QuickAccess.changed()
                }
            }
            YouTubeAsk.check(core)
        }
    }

    /** Work that outlives the page it started on, as linking Last.fm. */
    val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    /** The note above Connections, as the desktop's services-note. */
    var servicesNote by mutableStateOf("")
    /** The note above the account, as the desktop's settings-note. */
    var accountNote by mutableStateOf("")
}

/** A page of Settings, as a route's id. */
object SettingsPages {
    const val root = "tonearm:settings"
    /** The list of accounts, each opening a page of its own. */
    const val accounts = "tonearm:settings/accounts"
    const val tonearm = "tonearm:settings/tonearm"
    const val youtube = "tonearm:settings/youtube"
    const val spotify = "tonearm:settings/spotify"
    const val lastfm = "tonearm:settings/lastfm"
    const val discord = "tonearm:settings/discord"
    const val playback = "tonearm:settings/playback"
    const val soundSync = "tonearm:settings/sound-sync"
    const val equaliser = "tonearm:settings/equaliser"
    const val tv = "tonearm:settings/tv"
    const val appearance = "tonearm:settings/appearance"
    const val lyrics = "tonearm:settings/lyrics"
    const val downloads = "tonearm:settings/downloads"
    const val privacy = "tonearm:settings/privacy"
    const val waiting = "tonearm:settings/waiting"
    const val stealth = "tonearm:settings/stealth"
    const val assistants = "tonearm:settings/assistants"
    const val help = "tonearm:settings/help"
    const val statusLine = "tonearm:settings/status-line"
    const val signIn = "tonearm:settings/sign-in"
    const val spotifySignIn = "tonearm:settings/spotify-sign-in"

    fun isSettings(id: String) = id == root || id.startsWith("$root/")
}

/** The middle of the logo's red gradient (assets/logo.svg). */
internal val brandTonearm = Color(0xFFEC343A)
internal val brandYouTube = Color(0xFFFF0000)
internal val brandLastfm = Color(0xFFD51007)
internal val brandSpotify = Color(0xFF1DB954)
private val brandDiscord = Color(0xFF5865F2)
private val card = Color(0x0AFFFFFF)
private val pressedCard = Color(0x14FFFFFF)

@Composable
fun SettingsScreen(
    page: String,
    core: Core,
    onOpen: (String) -> Unit,
    onBack: () -> Unit,
    onToast: (String) -> Unit,
) {
    // Notes from linking and saving float up as a toast over the page,
    // rather than a line on top that pushes the cards down.
    LaunchedEffect(Prefs.servicesNote, Prefs.accountNote) {
        for (note in listOf(Prefs.servicesNote, Prefs.accountNote)) if (note.isNotEmpty()) onToast(note)
        Prefs.servicesNote = ""
        Prefs.accountNote = ""
    }
    when (page) {
        SettingsPages.signIn -> YouTubeSignIn(core, onBack, onToast)
        SettingsPages.spotifySignIn -> SpotifySignIn(core, onBack, onToast)
        else -> SettingsPage(
            title = when (page) {
                SettingsPages.accounts -> "Connections"
                SettingsPages.tonearm -> "Tonearm"
                SettingsPages.youtube -> "YouTube Music"
                SettingsPages.spotify -> "Spotify"
                SettingsPages.lastfm -> "Last.fm"
                SettingsPages.discord -> "Discord"
                SettingsPages.playback -> "Playback"
                SettingsPages.soundSync -> "Sound sync"
                SettingsPages.equaliser -> "Equaliser"
                SettingsPages.tv -> "What the TV shows"
                SettingsPages.appearance -> "Appearance"
                SettingsPages.lyrics -> "Lyrics"
                SettingsPages.downloads -> "Downloads and storage"
                SettingsPages.privacy -> "Privacy and history"
                SettingsPages.waiting -> "Waiting to send"
                SettingsPages.stealth -> "Stealth mode"
                SettingsPages.assistants -> "AI assistants"
                SettingsPages.help -> "Help"
                SettingsPages.statusLine -> "Status line"
                else -> "Settings"
            },
            onBack = onBack,
        ) {
            when (page) {
                SettingsPages.accounts -> AccountsPage(core, onOpen)
                SettingsPages.tonearm -> TonearmAccountPage(core, onToast)
                SettingsPages.youtube -> AccountPage(core, onOpen)
                SettingsPages.spotify -> ConnectionsPage(core, onOpen, spotify = true)
                SettingsPages.lastfm -> ConnectionsPage(core, onOpen, spotify = false)
                SettingsPages.discord -> DiscordPage(core)
                SettingsPages.playback -> PlaybackPage(core, onOpen)
                SettingsPages.soundSync -> SoundSyncPage()
                SettingsPages.equaliser -> EqualiserPage()
                SettingsPages.tv -> TvPage(core)
                SettingsPages.appearance -> AppearancePage(core)
                SettingsPages.lyrics -> LyricsPage(core, onOpen)
                SettingsPages.downloads -> DownloadsPage(core, onToast)
                SettingsPages.privacy -> PrivacyPage(core, onOpen, onToast)
                SettingsPages.waiting -> WaitingPage(core, onToast)
                SettingsPages.stealth -> StealthPage(core, onToast)
                SettingsPages.assistants -> AssistantsPage(core, onToast)
                SettingsPages.help -> HelpPage(core, onOpen, onToast)
                SettingsPages.statusLine -> StatusLinePage(core)
                else -> RootPage(onOpen)
            }
        }
    }
}

/** Stealth mode's page: its switch, what it hides, and when it turns
 *  itself off. The same switch is in the header's menu. */
@Composable
private fun StealthPage(core: Core, onToast: (String) -> Unit) {
    LaunchedEffect(Unit) { Stealth.refresh(core) }
    val view = Stealth.view ?: return
    Card {
        SwitchSetting(
            "Stealth mode",
            view.on,
            Modifier.padding(20.dp),
            subtitle = "Hides what you play from what is switched on below. It is also in the sidebar from your picture at the top of Home, and always off when Tonearm starts.",
        ) { on ->
            Stealth.set(core, on)
            onToast(if (on) "Stealth mode on" else "Stealth mode off")
        }
    }
    Card {
        Column(Modifier.padding(20.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
            SwitchSetting("Hide from friends", view.friends, subtitle = "Friend activity shows nothing new from you.") {
                core.setStealthHides(0u, it)
                Stealth.refresh(core)
            }
            SwitchSetting("Hide from Discord", view.discord, subtitle = "Your Discord status doesn't show the song.") {
                core.setStealthHides(1u, it)
                Stealth.refresh(core)
            }
            SwitchSetting("Hide from Last.fm", view.lastfm, subtitle = "Songs aren't scrobbled or shown as now playing.") {
                core.setStealthHides(2u, it)
                Stealth.refresh(core)
            }
        }
    }
    Card {
        ChoiceSetting(
            "Turn off after",
            "Stealth mode turns itself off once nothing has played for this long, as Tonearm Connect lets go of a device.",
            view.offAfter.map { "$it without playing" },
            view.offAfterChoice.toInt(),
            Modifier.padding(20.dp),
        ) {
            core.setStealthOffAfter(it.toUInt())
            Stealth.refresh(core)
        }
    }
}

/** A settings page: the back button, the page's title, and its cards. */
@Composable
private fun SettingsPage(title: String, onBack: () -> Unit, content: @Composable ColumnScope.() -> Unit) {
    val scroll = rememberScrollState()
    Box(Modifier.fillMaxSize()) {
        Column(
            Modifier.fillMaxSize().imePadding().verticalScroll(scroll).statusBarsPadding()
                .padding(start = 16.dp, end = 16.dp, bottom = 24.dp + LocalUnderPlayer.current),
            verticalArrangement = Arrangement.spacedBy(14.dp),
        ) {
            // The heading beside the back button.
            Row(Modifier.padding(top = 8.dp).heightIn(min = 56.dp), verticalAlignment = Alignment.CenterVertically) {
                Box(
                    Modifier.offset(x = (-8).dp).size(40.dp).clip(Tonearm.iconShape).clickable(onClick = onBack),
                    contentAlignment = Alignment.Center,
                ) {
                    Icon(Icons.back, role = IconRole.Nav)
                }
                // One line always: a title too long for it shrinks (to 20sp at
                // most) rather than wrapping, then ends in an ellipsis.
                androidx.compose.foundation.text.BasicText(
                    title,
                    modifier = Modifier.padding(start = 4.dp).weight(1f),
                    style = androidx.compose.ui.text.TextStyle(
                        color = Tonearm.text, fontFamily = Tonearm.font, fontWeight = FontWeight.ExtraBold,
                    ),
                    maxLines = 1,
                    overflow = androidx.compose.ui.text.style.TextOverflow.Ellipsis,
                    autoSize = androidx.compose.foundation.text.TextAutoSize.StepBased(
                        minFontSize = 20.sp, maxFontSize = 28.sp, stepSize = 1.sp,
                    ),
                )
            }
            content()
        }
        StatusBar(scroll.value > 0)
    }
}

@Composable
fun BackButton(onBack: () -> Unit) {
    Box(
        Modifier.statusBarsPadding().padding(8.dp).size(40.dp).clip(Tonearm.iconShape)
            .background(Color(0x9908080A)).clickable(onClick = onBack),
        contentAlignment = Alignment.Center,
    ) {
        Icon(Icons.back, role = IconRole.Nav)
    }
}

// ------------------------------------------------------------------- pages

/** The accounts, a row for each that opens its own page. */
@Composable
private fun AccountsPage(core: Core, onOpen: (String) -> Unit) {
    val youtube = rememberAccount(core)
    // Read again each time the page shows, so a sign in or out on an
    // account's page shows when coming back.
    val tonearm = core.tonearmAccount()
    val connections = remember { core.connections() }
    SubpageRow(
        title = "Tonearm",
        subtitle = tonearm?.let { "Signed in as ${it.email}" } ?: "Not signed in",
        logo = R.drawable.logo_tonearm,
        brand = brandTonearm,
    ) { onOpen(SettingsPages.tonearm) }
    SubpageRow(
        title = "YouTube Music",
        subtitle = when (val a = youtube) {
            AccountState.Loading -> null
            is AccountState.SignedIn -> "Signed in as ${a.account.name}"
            AccountState.SignedOut -> "Not signed in"
            AccountState.Unknown -> "Signed in"
        },
        logo = R.drawable.logo_youtubemusic,
        brand = brandYouTube,
    ) { onOpen(SettingsPages.youtube) }
    SubpageRow(
        title = "Spotify",
        subtitle = if (connections.canvasLinked) "Library, sync and Canvas" else "Not signed in",
        logo = R.drawable.logo_spotify,
        brand = brandSpotify,
    ) { onOpen(SettingsPages.spotify) }
    SubpageRow(
        title = "Last.fm",
        subtitle = connections.lastfmUser.let { if (it.isNotEmpty()) "Linked as $it" else "Not linked" },
        logo = R.drawable.logo_lastfm,
        brand = brandLastfm,
    ) { onOpen(SettingsPages.lastfm) }
    SubpageRow(
        title = "Discord",
        subtitle = if (connections.discordAccountLinked) "Linked as ${connections.discordAccountName}" else if (connections.discordOn) "On" else "Off",
        logo = R.drawable.logo_discord,
        brand = brandDiscord,
    ) { onOpen(SettingsPages.discord) }
    // The account's switch: only signed in, as the phone has no local server.
    if (tonearm != null) {
        SubpageRow(
            title = "AI assistants",
            subtitle = if (core.assistantsOn()) "On" else "Off",
            icon = Icons.robot,
        ) { onOpen(SettingsPages.assistants) }
    }
}

/** AI assistants (docs/assistants-cloud.md): the account's one switch. With
 *  no Windows computer online, an assistant uses this phone's basic controls. */
@Composable
private fun AssistantsPage(core: Core, onToast: (String) -> Unit) {
    var on by remember { mutableStateOf(core.assistantsOn()) }
    val scope = rememberCoroutineScope()
    var refresh by remember { mutableIntStateOf(0) }
    // Run off the main thread; a failure shows as a toast and gives null.
    suspend fun <T> account(work: () -> T): T? =
        withContext(Dispatchers.IO) { runCatching(work) }.onFailure { onToast(it.message ?: "Something went wrong") }.getOrNull()
    val connected by produceState<List<ConnectedAssistant>?>(null, refresh) {
        value = account { core.connectedAssistants() }
    }
    Card {
        SwitchSetting(
            "Let AI assistants control Tonearm",
            on,
            Modifier.padding(20.dp),
            subtitle = "Ask Claude, or another assistant that supports MCP, to play music, change your queue, make a playlist or mix two songs together. For all your devices on your Tonearm account. With only this phone online, it can play, pause, skip and queue songs. Set an assistant up from Tonearm on a Windows computer.",
        ) {
            on = it
            core.setAssistantsOn(it)
            Prefs.syncSoon(core, wait = 0)
        }
    }
    val list = connected
    if (!list.isNullOrEmpty()) {
        Card {
            Column(Modifier.padding(20.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                Title("Connected assistants", size = 16.sp)
                list.forEach { a ->
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Column(Modifier.weight(1f).padding(end = 14.dp), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                            Title(a.name, size = 16.sp, lines = 2)
                            Dim(a.about, 14.sp, lines = 2)
                        }
                        PillButton("Disconnect", danger = true) {
                            scope.launch {
                                if (account { core.disconnectAssistant(a.id) } != null) onToast("Disconnected")
                                refresh++
                            }
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun RootPage(onOpen: (String) -> Unit) {
    SettingsPageRow(title = "Connections", icon = Icons.connections) {
        onOpen(SettingsPages.accounts)
    }
    SettingsPageRow(title = "Playback", icon = Icons.speakerHigh) {
        onOpen(SettingsPages.playback)
    }
    SettingsPageRow(title = "Appearance", icon = Icons.palette) {
        onOpen(SettingsPages.appearance)
    }
    SettingsPageRow(title = "Lyrics", icon = Icons.lyrics) {
        onOpen(SettingsPages.lyrics)
    }
    SettingsPageRow(title = "Downloads and storage", icon = Icons.download) {
        onOpen(SettingsPages.downloads)
    }
    SettingsPageRow(title = "Privacy and history", logo = R.drawable.ic_stealth) {
        onOpen(SettingsPages.privacy)
    }
    SettingsPageRow(title = "Help", icon = Icons.question) {
        onOpen(SettingsPages.help)
    }
}

/** The version and its updates, and what helps when something goes wrong. */
@Composable
private fun HelpPage(core: Core, onOpen: (String) -> Unit, onToast: (String) -> Unit) {
    val context = LocalContext.current
    val version = remember { Updater.current(context) }
    Card {
        Column(Modifier.padding(20.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
            Title("Tonearm $version", size = 16.sp)
            if (BuildConfig.SELF_UPDATES) Updates(core, context)
            else Dim("Updates come from Google Play.", 14.sp)
            PillButton("Report a problem", modifier = Modifier.padding(top = 4.dp)) {
                runCatching { context.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(uniffi.tonearm_android.reportLink(version)))) }
            }
        }
    }
    SettingsHeading("For fixing problems")
    val scope = rememberCoroutineScope()
    // Android's save screen, then the log written where it says.
    val saveLog = androidx.activity.compose.rememberLauncherForActivityResult(
        androidx.activity.result.contract.ActivityResultContracts.CreateDocument("text/plain"),
    ) { uri ->
        if (uri == null) return@rememberLauncherForActivityResult
        scope.launch {
            val result = withContext(Dispatchers.IO) {
                runCatching {
                    val out = context.contentResolver.openOutputStream(uri, "wt") ?: error("Couldn't open the file")
                    out.use { it.write(core.logText().toByteArray()) }
                }
            }
            onToast(result.fold({ "Saved the log" }, { "Couldn't save the log: ${it.message}" }))
        }
    }
    Card {
        SettingRow(
            "Logs",
            "What Tonearm writes down as it runs, and why it closed if it did. Save a copy to send when reporting a problem.",
            Modifier.padding(20.dp),
        ) {
            PillButton("Save a copy") { saveLog.launch("tonearm-log.txt") }
        }
    }
    SubpageRow("Status line", "More about the stream, under the seek bar", icon = Icons.text) {
        onOpen(SettingsPages.statusLine)
    }
}

/** The version card's updates: how the last check went, and what to do next. */
@Composable
private fun Updates(core: Core, context: android.content.Context) {
    val state = Updater.state
    val found = Updater.available
    val busy = state.busy
    Dim(updateStatus(), 14.sp, lines = 4)
    // Room for the bar always, so the buttons never move.
    UpdateBar(Modifier.padding(vertical = 6.dp))
    Row(verticalAlignment = Alignment.CenterVertically) {
        when {
            busy -> PillButton(
                when (state) {
                    Updater.State.Checking -> "Checking…"
                    Updater.State.Installing -> "Installing…"
                    else -> "Downloading…"
                },
            ) {}
            found != null -> {
                PillButton(if (state is Updater.State.Failed) "Try again" else "Update to $found", primary = true) {
                    Updater.start(core, context)
                }
                if (Updater.notes.isNotBlank()) {
                    Spacer(Modifier.width(10.dp))
                    PillButton("What's new") { Updater.prompt = true }
                }
            }
            else -> PillButton("Check for updates") {
                Prefs.scope.launch { Updater.check(core, context, quiet = false) }
            }
        }
    }
}

internal sealed interface AccountState {
    data object Loading : AccountState
    data object SignedOut : AccountState
    /** Signed in to YouTube Music, but it couldn't say as whom, as offline. */
    data object Unknown : AccountState
    data class SignedIn(val account: Account) : AccountState
}

/**
 * The account's picture: a sweeping bone while the account is asked for
 * (and while the picture itself loads, through [Art]); a faint circle with
 * a person when signed out or there is no picture.
 */
@Composable
internal fun AccountPhoto(account: AccountState, size: androidx.compose.ui.unit.Dp, shape: androidx.compose.ui.graphics.Shape = CircleShape) {
    val a = (account as? AccountState.SignedIn)?.account
    when {
        account is AccountState.Loading -> Bone(Modifier.size(size).outlined(shape), shape)
        a != null && a.photo.isNotEmpty() -> Art(a.photo, size, shape)
        else -> Box(Modifier.size(size).clip(shape).background(Color(0x14FFFFFF)), contentAlignment = Alignment.Center) {
            ArtGlyph(Icons.artist, box = size, tone = IconTone.Idle)
        }
    }
}

/** Who is signed in to YouTube Music. Asked again when the sign in changes. */
@Composable
internal fun rememberAccount(core: Core): AccountState =
    rememberKept(core, AccountKept.youtube) { if (core.signedIn()) core.account() else null }

/** You: the Tonearm profile, else the YouTube Music account. Asked again
 *  when either changes; [friends] says when the profile did. */
@Composable
internal fun rememberYou(core: Core, friends: FriendsView?): AccountState =
    rememberKept(core, AccountKept.you, friends?.me?.person) { core.you() }

/** Starts from the last answer, so a header drawn again (every tab has its
 *  own) keeps the picture up instead of loading it again. */
@Composable
private fun rememberKept(core: Core, kept: AccountKept, key: Any? = null, ask: () -> Account?): AccountState {
    val state by produceState(kept.last ?: AccountState.Loading, Prefs.version, key, Connection.online) {
        value = withContext(Dispatchers.IO) {
            ask()?.let { AccountState.SignedIn(it) } ?: if (core.signedIn()) AccountState.Unknown else AccountState.SignedOut
        }.also { kept.last = it }
    }
    return state
}

/** The last answer, while the app runs. */
private class AccountKept {
    @Volatile var last: AccountState? = null

    companion object {
        val youtube = AccountKept()
        val you = AccountKept()
    }
}

/** "Your other devices use Eli (@eli).", while this phone doesn't. Else empty. */
@Composable
internal fun rememberYouTubeNote(core: Core): String {
    val note by produceState("", Prefs.version) { value = withContext(Dispatchers.IO) { core.youtubeNote() } }
    return note
}

/** The question which Google account to use here, once the core has one. */
object YouTubeAsk {
    var question by mutableStateOf<uniffi.tonearm_android.YouTubeQuestion?>(null)
        private set

    /** Blocks on the network now and then. */
    fun check(core: Core) {
        question = runCatching { core.youtubeQuestion() }.getOrNull()
    }

    fun answered(core: Core) {
        question = null
        Prefs.scope.launch { core.youtubeAnswered() }
    }
}

@Composable
private fun AccountPage(core: Core, onOpen: (String) -> Unit) {
    val scope = rememberCoroutineScope()
    val account = rememberAccount(core)
    val signedIn = account is AccountState.SignedIn || account is AccountState.Unknown
    Section(
        title = "YouTube Music",
        logo = R.drawable.logo_youtubemusic,
        brand = brandYouTube,
        about = if (account is AccountState.SignedOut) {
            "Sign in with your Google account on the YouTube Music page that opens. Tonearm keeps the sign in on this phone and sends it only to music.youtube.com."
        } else {
            "Your library, playlists and recommendations come from this account. The sign in stays on this phone and is sent only to music.youtube.com."
        },
    ) {
        // Who it is, its picture and name; skeletons hold the room while
        // the account is asked for.
        if (account !is AccountState.SignedOut) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                val a = (account as? AccountState.SignedIn)?.account
                AccountPhoto(account, 56.dp)
                Column(Modifier.padding(start = 14.dp).weight(1f).height(46.dp), verticalArrangement = Arrangement.Center) {
                    if (account is AccountState.Unknown) {
                        Dim(if (Connection.online) "Couldn't load your account." else "Your name and picture show once you're back online.", 14.sp, lines = 2)
                    } else if (a == null) {
                        TextSkeleton(0.6f, 18.dp)
                        Spacer(Modifier.height(6.dp))
                        TextSkeleton(0.4f, 14.dp)
                    } else {
                        Title(a.name, size = 18.sp, weight = FontWeight.Bold)
                        if (a.handle.isNotEmpty()) Dim(a.handle, 14.sp)
                    }
                }
            }
        }
        val note = rememberYouTubeNote(core)
        if (note.isNotEmpty()) {
            Dim(note, 14.sp, lines = 3)
            if (signedIn) PillButton("Switch account") { Prefs.accountNote = ""; onOpen(SettingsPages.signIn) }
        }
        AccountRow(
            linked = signedIn,
            title = when (account) {
                is AccountState.SignedIn -> "Signed in as ${account.account.name}"
                AccountState.SignedOut -> "Not signed in"
                AccountState.Unknown -> "Signed in"
                AccountState.Loading -> ""
            },
            linkText = "Sign in",
            unlinkText = "Sign out",
            onLink = { Prefs.accountNote = ""; onOpen(SettingsPages.signIn) },
            onUnlink = {
                scope.launch {
                    withContext(Dispatchers.IO) { core.signOut() }
                    forgetPages()
                    Prefs.changed()
                }
            },
        )
    }
}

/** What the Status line page adds under the seek bar, listed by the core. */
@Composable
private fun StatusLinePage(core: Core) {
    var switches by remember(Prefs.version) { mutableStateOf(uniffi.tonearm_android.devStatusSwitches()) }
    Card {
        Column(Modifier.padding(20.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
            switches.forEachIndexed { index, switch ->
                SwitchSetting(switch.title, switch.on, subtitle = switch.about) {
                    uniffi.tonearm_android.setDevStatus(index.toUInt(), it)
                    switches = uniffi.tonearm_android.devStatusSwitches()
                    Prefs.syncSoon(core)
                }
            }
        }
    }
}

@Composable
private fun PlaybackPage(core: Core, onOpen: (String) -> Unit) {
    SettingsHeading("Sound")
    Card {
        ChoiceSetting(
            "Playback quality on Wi-Fi",
            "Low uses the least data, at 48 kbps. Normal is 128 kbps. High is the best YouTube has for the song (256 kbps for some), and drops to Normal on a slow connection; Always high never does.",
            remember(Prefs.version) { core.qualityChoices(false) },
            Modifier.padding(20.dp),
        ) {
            core.setQuality(false, it.toUInt())
        }
    }
    Card {
        ChoiceSetting(
            "Playback quality on mobile data",
            "The same, while the phone is on mobile data.",
            remember(Prefs.version) { core.qualityChoices(true) },
            Modifier.padding(20.dp),
        ) {
            core.setQuality(true, it.toUInt())
        }
    }
    Card {
        ChoiceSetting(
            "Volume levelling",
            "Plays every song at about the same loudness, using YouTube's own measure of each one. Loud also lifts quiet songs a little.",
            remember(Prefs.version) { core.levellingChoices() },
            Modifier.padding(20.dp),
        ) {
            core.setLevelling(it.toUInt())
            Prefs.syncSoon(core)
        }
    }
    val equaliser = remember { equaliserView() }
    SubpageRow("Equaliser", if (equaliser.on) equaliser.presets[equaliser.preset.toInt()] else "Off", icon = Icons.equaliser) {
        onOpen(SettingsPages.equaliser)
    }
    SettingsHeading("Between songs")
    CrossfadeCard(core)
    Card {
        var on by remember(Prefs.version) { mutableStateOf(core.crossfadeManual()) }
        SwitchSetting("Crossfade when you change songs", on, Modifier.padding(20.dp)) {
            on = it
            core.setCrossfadeManual(it)
            Prefs.syncSoon(core)
        }
    }
    SettingsHeading("Videos and TV")
    Card {
        ChoiceSetting(
            "Music videos",
            "A music video plays in the cover's place, in step with the song. Wi-Fi only keeps to the still frame on mobile data.",
            remember(Prefs.version) { core.musicVideosChoices() },
            Modifier.padding(20.dp),
        ) {
            core.setMusicVideos(it.toUInt())
            Prefs.changed()
            Prefs.syncSoon(core)
        }
    }
    SubpageRow("What the TV shows", "Lyrics, album cover, song titles and up next", icon = Icons.tv) {
        onOpen(SettingsPages.tv)
    }
}

/** Off, Basic or Automix, and how long once it is on: on Playback and the
 *  setup screen. */
@Composable
internal fun CrossfadeCard(core: Core) {
    Card {
        // Off, Basic or Automix, and how long for Basic (Automix picks its own length).
        val types = remember(Prefs.version) { core.crossfadeTypeChoices() }
        var type by remember(types) { mutableIntStateOf(types.selected.toInt()) }
        var length by remember(Prefs.version, type) { mutableIntStateOf(core.crossfadeChoices().selected.toInt()) }
        Column(Modifier.padding(20.dp)) {
            ChoiceSetting(
                "Crossfade",
                "Basic fades from song to song the same way every time. Automix mixes like a DJ: it listens to each song first, beat matches the next one in on the phrase, and skips a silent intro. Playlists in mix mode always mix.",
                types,
            ) {
                core.setCrossfadeType(it.toUInt())
                type = it
                Prefs.syncSoon(core)
            }
            AnimatedVisibility(type == 1) {
                val lengths = remember { core.crossfadeChoices().names.drop(1) }
                StepSlider(lengths, (length - 1).coerceAtLeast(0), Modifier.padding(top = 4.dp)) {
                    length = it + 1
                    core.setCrossfade((it + 1).toUInt())
                    Prefs.syncSoon(core)
                }
            }
        }
    }
}

@Composable
private fun AppearancePage(core: Core) {
    // Grouped under headings, as on the desktop.
    SettingsHeading("Covers", "What shows in the cover's place.")
    Card {
        Column {
            ChoiceSetting(
                "Now playing cover",
                "What Now playing shows for the cover. Animated cover is the album's moving cover from Apple Music, when it has one. Without a clip, the still cover shows.",
                remember(Prefs.version) { core.coverChoices() },
                Modifier.padding(20.dp),
            ) {
                core.setCover(it.toUInt())
                Prefs.changed()
                Prefs.syncSoon(core)
            }
            SettingsDivider()
            var coverPulse by remember(Prefs.version) { mutableStateOf(core.coverPulse()) }
            SwitchSetting(
                "Pulse with the bass",
                coverPulse,
                Modifier.padding(20.dp),
                subtitle = "The Now playing cover grows a little on each bass hit, in time with the song. Once Tonearm has analysed the song.",
            ) {
                coverPulse = it
                core.setCoverPulse(it)
                Prefs.changed()
                Prefs.syncSoon(core)
            }
            SettingsDivider()
            var movingPages by remember(Prefs.version) { mutableStateOf(core.movingPages()) }
            SwitchSetting(
                "Moving pictures on pages",
                movingPages,
                Modifier.padding(20.dp),
                subtitle = "Album and artist pages play their moving picture from Apple Music, when they have one.",
            ) {
                movingPages = it
                core.setMovingPages(it)
                Prefs.changed()
                Prefs.syncSoon(core)
            }
        }
    }
    SettingsHeading("Look", "The cover's colours behind Now playing, and how smoothly things move.")
    Card {
        Column {
            ChoiceSetting(
                "Background style",
                "How the cover's colours move behind Now playing. Flowing swirls them like ink in water. Mesh drifts soft patches of the cover's main colours past each other.",
                remember(Prefs.version) { core.backdropStyleChoices() },
                Modifier.padding(20.dp),
            ) {
                core.setBackdropStyle(it.toUInt())
                Prefs.changed()
            }
            SettingsDivider()
            var holidays by remember(Prefs.version) { mutableStateOf(core.holidayThemes()) }
            SwitchSetting(
                "Holiday themes",
                holidays,
                Modifier.padding(20.dp),
                subtitle = "Dresses Tonearm up by itself: fairy lights and snow through December.",
            ) {
                holidays = it
                core.setHolidayThemes(it)
                Season.refresh(core)
                Prefs.syncSoon(core)
            }
            SettingsDivider()
            val activity = LocalContext.current as? android.app.Activity
            if (activity != null) {
                remember { SmoothMotion.load(activity) }
                SwitchSetting(
                    "Smooth motion",
                    SmoothMotion.on,
                    Modifier.padding(20.dp),
                    subtitle = "Keeps the screen at its fastest refresh rate while Tonearm is open, even in Battery Saver, so scrolling and animations stay smooth. Uses more battery. Android may still slow it when the phone is hot. On this phone only.",
                ) { SmoothMotion.set(activity, it) }
            }
        }
    }
}

@Composable
private fun LyricsPage(core: Core, onOpen: (String) -> Unit) {
    Card {
        Column {
            ChoiceSetting(
                "Translate lyrics",
                "Shows a translation under each line of lyrics. The lyrics' own translation is used when they have one, and Google Translate otherwise.",
                remember(Prefs.version) { core.translateChoices() },
                Modifier.padding(20.dp),
            ) {
                core.setTranslate(it.toUInt())
                Prefs.changed()
                Prefs.syncSoon(core)
            }
            SettingsDivider()
            var videoLyrics by remember(Prefs.version) { mutableStateOf(core.videoLyrics()) }
            SwitchSetting(
                "Lyrics on fullscreen videos",
                videoLyrics,
                Modifier.padding(20.dp),
                subtitle = "Shows the line being sung along the bottom of a music video while it fills the screen. The lyrics button beside the seek bar there turns it on and off too.",
            ) {
                videoLyrics = it
                core.setVideoLyrics(it)
                Prefs.syncSoon(core)
            }
            SettingsDivider()
            val context = LocalContext.current
            remember { LyricHaptics.load(context) }
            SwitchSetting(
                "Feel the lyrics",
                LyricHaptics.on,
                Modifier.padding(20.dp),
                subtitle = "A tick as each line snaps into place, and a lighter one for each line you scroll past. On this phone only.",
            ) { LyricHaptics.set(context, it) }
        }
    }
    SettingsHeading("Timing")
    SubpageRow("Sound sync", "Lyrics and visuals in step with what you hear", icon = Icons.speakerHigh) {
        onOpen(SettingsPages.soundSync)
    }
}

/** What the TV shows when you cast to it. */
@Composable
private fun TvPage(core: Core) {
    Card {
        Column {
            for ((part, title) in listOf("Lyrics", "Album cover", "Song titles", "Up next").withIndex()) {
                if (part > 0) SettingsDivider()
                var on by remember(Prefs.version) { mutableStateOf(core.castPart(part.toUInt())) }
                SwitchSetting(title, on, Modifier.padding(20.dp)) {
                    on = it
                    core.setCastPart(part.toUInt(), it)
                    Prefs.syncSoon(core)
                }
            }
        }
    }
}

/** A settings page's heading over a card of settings, with what they are
 *  about under it when there is something to say. */
@Composable
private fun SettingsHeading(title: String, about: String? = null) {
    Column(Modifier.padding(top = 8.dp), verticalArrangement = Arrangement.spacedBy(2.dp)) {
        Title(title, size = 20.sp, weight = FontWeight.ExtraBold)
        if (about != null) {
            Text(
                about,
                color = Tonearm.dim, fontFamily = Tonearm.font, fontSize = 14.sp, lineHeight = 19.sp,
            )
        }
    }
}

/** A thin line between two settings in a card, short of its edges. */
@Composable
internal fun SettingsDivider() {
    Box(Modifier.fillMaxWidth().padding(horizontal = 20.dp).height(1.dp).background(Color(0x0FFFFFFF)))
}

/** Which songs download by themselves, over what, and how good; then the
 *  room songs take. */
@Composable
private fun DownloadsPage(core: Core, onToast: (String) -> Unit) {
    SettingsHeading("Downloads")
    Card {
        SwitchedSlider(
            "Smart downloads",
            remember { core.smartDownloadsChoices() },
            remembered = remember { core.smartDownloadsLast().toInt() },
            Modifier.padding(20.dp),
            subtitle = "Keeps the songs you play most and like on this phone, picked again each day over Wi-Fi. They never take the place of songs you downloaded yourself.",
        ) {
            // On past leaving the page: the songs are picked over the network.
            Prefs.scope.launch { core.setSmartDownloads(it.toUInt()) }
        }
    }
    Card {
        var metered by remember { mutableStateOf(!core.downloadsWifiOnly()) }
        SwitchSetting(
            "Download on mobile data",
            metered,
            Modifier.padding(20.dp),
            subtitle = "Off, downloads wait for Wi-Fi. Smart downloads, and new songs in playlists you have downloaded, always do.",
        ) {
            metered = it
            core.setDownloadsWifiOnly(!it)
        }
    }
    Card {
        ChoiceSetting(
            "Download quality",
            "The quality songs download at, on any connection. A song already in the cache at that quality or better is kept rather than fetched again.",
            remember(Prefs.version) { core.downloadQualityChoices() },
            Modifier.padding(20.dp),
        ) {
            core.setDownloadQuality(it.toUInt())
        }
    }
    SettingsHeading("Storage")
    val scope = rememberCoroutineScope()
    // Counting the cache reads the disk, so it comes a moment later; its
    // line keeps its room meanwhile.
    var epoch by remember { mutableIntStateOf(0) }
    val note by produceState<String?>(null, epoch) {
        value = withContext(Dispatchers.IO) { core.storageNote() }
    }
    Card {
        Column(Modifier.padding(20.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
            SwitchedSlider(
                "Song cache",
                remember { core.cacheChoices() },
                remembered = remember { core.cacheLast().toInt() },
            ) {
                scope.launch {
                    withContext(Dispatchers.IO) { core.setCache(it.toUInt()) }
                    epoch++
                }
            }
            SettingRow("Storage", note, subtitleSkeleton = note == null) {
                PillButton("Clear cache") {
                    scope.launch {
                        withContext(Dispatchers.IO) { core.clearCache() }
                        epoch++
                        onToast("Cache cleared")
                    }
                }
            }
        }
    }
}

@Composable
private fun PrivacyPage(core: Core, onOpen: (String) -> Unit, onToast: (String) -> Unit) {
    val scope = rememberCoroutineScope()
    LaunchedEffect(Unit) { Stealth.refresh(core) }
    SubpageRow("Stealth mode", if (Stealth.view?.on == true) "On" else "Off", logo = R.drawable.ic_stealth) {
        onOpen(SettingsPages.stealth)
    }
    SettingsHeading("History")
    var clearing by remember { mutableStateOf(false) }
    val signedIn = remember(Prefs.version) { core.connections().tonearmSignedIn }
    Card {
        SettingRow(
            "Listening history",
            "Tonearm remembers what you play and open on this phone, and your recent searches, and puts what you play first in search. " +
                if (signedIn) "What you play is also kept with your Tonearm account for your listening stats, and Clear forgets it on every device."
                else "It stays on this phone, in storage only Tonearm can read.",
            Modifier.padding(20.dp),
        ) {
            PillButton("Clear") { clearing = true }
        }
    }
    val waiting = remember { waitingLine() }
    SubpageRow("Waiting to send", waiting, icon = Icons.clock) { onOpen(SettingsPages.waiting) }
    if (clearing) {
        ConfirmDialog(
            title = core.clearHistoryTitle(),
            text = core.clearHistoryAbout(),
            confirm = "Clear",
            danger = true,
            onDismiss = { clearing = false },
        ) {
            clearing = false
            scope.launch {
                withContext(Dispatchers.IO) { core.clearHistory() }
                // Home's kept page still shows what was played.
                forgetPages()
                onToast("Listening history cleared")
            }
        }
    }
}

/** The most plays listed for each service; the rest are counted. */
private const val WAITING_SHOWN = 100

/**
 * Plays not yet told to Last.fm or YouTube Music: from offline, or while
 * either couldn't be reached. They go by themselves once they can; Send now
 * tries at once.
 */
@Composable
private fun WaitingPage(core: Core, onToast: (String) -> Unit) {
    val scope = rememberCoroutineScope()
    var epoch by remember { mutableIntStateOf(0) }
    val waiting = remember(epoch) { waitingPlays() }
    var sending by remember { mutableStateOf(false) }
    Card {
        SettingRow(
            remember(epoch) { waitingLine() },
            "Plays from while the phone was offline, or Last.fm or YouTube Music couldn't be reached, are sent by themselves once they can be, with the time they were played. Last.fm takes plays up to 14 days old.",
            Modifier.padding(20.dp),
        ) {
            PillButton("Send now", enabled = waiting.isNotEmpty() && !sending) {
                sending = true
                scope.launch {
                    withContext(Dispatchers.IO) { core.sendWaiting() }
                    sending = false
                    epoch++
                    onToast(if (waitingPlays().isEmpty()) "Sent" else "Some couldn't be sent yet")
                }
            }
        }
    }
    for (lastfm in listOf(true, false)) {
        val plays = waiting.filter { it.lastfm == lastfm }
        if (plays.isEmpty()) continue
        Card {
            Column(Modifier.padding(20.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                if (lastfm) {
                    SectionHeading("Last.fm", R.drawable.logo_lastfm, brandLastfm)
                } else {
                    SectionHeading("YouTube Music", R.drawable.logo_youtubemusic, brandYouTube)
                }
                plays.take(WAITING_SHOWN).forEach { play ->
                    Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
                        Title(play.title, size = 16.sp)
                        Dim(play.line, 14.sp)
                    }
                }
                if (plays.size > WAITING_SHOWN) Dim("And ${plays.size - WAITING_SHOWN} more", 14.sp)
            }
        }
    }
}

@Composable
private fun ConnectionsPage(core: Core, onOpen: (String) -> Unit, spotify: Boolean) {
    val context = LocalContext.current
    var shown by remember { mutableStateOf(core.connections()) }
    // Read again as Last.fm links in the background.
    LaunchedEffect(Unit) {
        while (true) {
            delay(1000)
            shown = core.connections()
        }
    }
    val c = shown
    var lastfmKey by remember { mutableStateOf(c.lastfmKey) }
    var lastfmSecret by remember { mutableStateOf(c.lastfmSecret) }
    // The Spotify sign in, in a card of its own: the desktop copies the
    // sp_dc cookie by hand; a phone has a web view to sign in with.
    if (spotify) Card {
        Column(Modifier.padding(20.dp)) {
        AccountRow(
            divider = false,
            linked = c.canvasLinked,
            title = if (c.canvasLinked) "Spotify sign in connected" else "Spotify sign in not connected",
            subtitle = if (c.canvasLinked) {
                "Your Spotify playlists are under Library. The sign in stays on this phone."
            } else {
                "Connect opens Spotify's sign in page. The sign in stays on this phone. It is a private Spotify sign in, so it can stop working when Spotify changes its web player; connect again then."
            },
            onLink = { onOpen(SettingsPages.spotifySignIn) },
            onUnlink = {
                core.canvasUnlink()
                Prefs.servicesNote = "Spotify sign in removed"
                shown = core.connections()
            },
        )
        }
    }
    if (!spotify) Section(
        title = "Last.fm",
        logo = R.drawable.logo_lastfm,
        brand = brandLastfm,
        about = "Keeps a record of what you listen to. A track scrobbles after it has played for half its duration or four minutes." +
            if (c.lastfmBuiltin) "" else " This build has no Last.fm keys of its own. Enter an API key and shared secret from last.fm/api/account/create.",
    ) {
        if (!c.lastfmBuiltin && c.lastfmUser.isEmpty()) {
            Field(lastfmKey, { lastfmKey = it }, "Last.fm API key")
            Field(lastfmSecret, { lastfmSecret = it }, "Last.fm shared secret", secret = true)
        }
        val linked = c.lastfmUser.isNotEmpty()
        AccountRow(
            linked = linked,
            title = if (linked) "Linked as ${c.lastfmUser}" else "Not linked",
            subtitle = if (linked) "" else "Connect opens Last.fm in your browser. Approve Tonearm there and it links by itself.",
            onLink = { linkLastfm(core, context, lastfmKey, lastfmSecret) { shown = core.connections() } },
            onUnlink = {
                core.lastfmUnlink()
                Prefs.servicesNote = "Last.fm is unlinked"
                shown = core.connections()
            },
        )
    }
    // On this phone only, with its Last.fm sign in. Off unless turned on.
    if (!spotify && c.lastfmUser.isNotEmpty()) Card {
        SwitchSetting(
            "Love liked songs",
            c.lastfmLove,
            Modifier.padding(20.dp),
            subtitle = "Liking a song here loves it on Last.fm, and taking the like back unloves it.",
        ) {
            core.setLastfmLove(it)
            shown = core.connections()
        }
    }
}

/** Discord Rich Presence: through the Tonearm account (any device, no
 *  Discord app needed), or through the Discord app on this phone. */
@Composable
private fun DiscordPage(core: Core) {
    val context = LocalContext.current
    var shown by remember { mutableStateOf(core.connections()) }
    val c = shown
    var appId by remember { mutableStateOf("") }
    // A Discord sign-in under way in the browser: waiting for the account to say linked.
    var waiting by remember { mutableStateOf(false) }
    // Discord has to be on the phone, and signed in, for the app way to show.
    val installed = remember {
        runCatching { context.packageManager.getPackageInfo("com.discord", 0); true }.getOrDefault(false)
    }
    // Linked or unlinked on another device since this page last looked.
    LaunchedEffect(Unit) {
        if (c.tonearmSignedIn) {
            withContext(Dispatchers.IO) { runCatching { core.discordLinkRefresh() } }
            shown = core.connections()
        }
    }
    // Asks the account every few seconds, for five minutes, whether the
    // user approved Tonearm on Discord's page.
    LaunchedEffect(waiting) {
        if (!waiting) return@LaunchedEffect
        val until = System.currentTimeMillis() + 300_000
        while (System.currentTimeMillis() < until) {
            delay(3000)
            val linked = withContext(Dispatchers.IO) { runCatching { core.discordLinkRefresh() }.getOrDefault(false) }
            if (linked) {
                shown = core.connections()
                Prefs.servicesNote = "Discord is linked as ${shown.discordAccountName}. Your status shows from any of your devices."
                waiting = false
                return@LaunchedEffect
            }
        }
        waiting = false
        Prefs.servicesNote = "Discord did not confirm in time. Tap Link Discord to try again."
    }
    Section(
        title = "Discord",
        logo = R.drawable.logo_discord,
        brand = brandDiscord,
        about = "Shows what you are listening to on your Discord profile." +
            if (c.discordBuiltin) "" else " This build has no Discord application of its own. Enter an application ID from discord.com/developers, with the Social SDK enabled.",
    ) {}
    // Each setting in a card of its own, as on Playback.
    Card {
        ChoiceSetting(
            "Listening to",
            "What Discord repeats after Listening to in the member list.",
            listOf("Artist", "Song", "Tonearm"),
            c.discordStatus.toInt(),
            Modifier.padding(20.dp),
        ) {
            core.setDiscordStatus(it.toUInt())
            Prefs.syncSoon(core)
            shown = core.connections()
        }
    }
    Card {
        SwitchSetting(
            "Listen along button",
            c.discordPartyButton,
            Modifier.padding(20.dp),
            subtitle = "While you host a Party, your status shows a Listen along button that opens its join link. Anyone who can see your status can join. Shows through your Tonearm account's link or a computer's Discord app.",
        ) {
            core.setDiscordPartyButton(it)
            Prefs.syncSoon(core)
            shown = core.connections()
        }
    }
    Card {
        SwitchSetting(
            "Last.fm plays",
            c.discordPlays,
            Modifier.padding(20.dp),
            subtitle = "A Last.fm badge on your status's cover shows how many times you've played the song when hovered" +
                if (c.lastfmUser.isNotEmpty()) "." else ". Link Last.fm first.",
        ) {
            core.setDiscordPlays(it)
            Prefs.syncSoon(core)
            shown = core.connections()
        }
    }
    // Through the Tonearm account: any device, no Discord app.
    if (c.discordBuiltin && c.tonearmSignedIn) Card {
        Column(Modifier.padding(20.dp)) {
            AccountRow(
                divider = false,
                linked = c.discordAccountLinked,
                title = when {
                    c.discordAccountLinked -> "Linked as ${c.discordAccountName}"
                    waiting -> "Waiting for Discord"
                    else -> "Show it from any device"
                },
                subtitle = when {
                    c.discordAccountLinked -> "Your status shows whenever any of your devices plays, even without the Discord app. Unlinking stops it on all of them."
                    waiting -> "Approve Tonearm on the Discord page that opened, then come back. Tonearm links by itself."
                    else -> "Link Discord to your Tonearm account. Your status then shows from your phone and computers alike, with no Discord app needed."
                },
                linkText = if (waiting) "Open again" else "Link Discord",
                unlinkText = "Unlink",
                onLink = {
                    Prefs.servicesNote = "Opening Discord"
                    Prefs.scope.launch {
                        val url = try {
                            core.discordLinkBegin()
                        } catch (e: Exception) {
                            Prefs.servicesNote = e.message ?: "Couldn't reach the Tonearm server"
                            return@launch
                        }
                        withContext(Dispatchers.Main) {
                            runCatching {
                                context.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(url)).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
                            }
                            Prefs.servicesNote = ""
                            waiting = true
                        }
                    }
                },
                onUnlink = {
                    waiting = false
                    Prefs.scope.launch {
                        val note = try {
                            core.discordUnlink()
                            "Discord is unlinked from your Tonearm account"
                        } catch (e: Exception) {
                            e.message ?: "Couldn't reach the Tonearm server"
                        }
                        withContext(Dispatchers.Main) {
                            Prefs.servicesNote = note
                            shown = core.connections()
                        }
                    }
                },
            )
        }
    } else if (c.discordBuiltin) Card {
        Text(
            "Sign in to your Tonearm account to show your status from any device, even without the Discord app.",
            color = Tonearm.dim, fontFamily = Tonearm.font, fontSize = 14.sp, lineHeight = 20.sp,
            modifier = Modifier.padding(20.dp),
        )
    }
    // Through the Discord app on this phone, without the account.
    if (!c.discordAccountLinked) Card {
        Column(Modifier.padding(20.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
        if (!c.discordBuiltin && !c.discordOn) {
            Field(appId, { appId = it }, "Discord application ID")
        }
        AccountRow(
            divider = !c.discordBuiltin && !c.discordOn,
            linked = c.discordOn,
            title = if (c.discordOn) "On for this phone" else "Only this phone",
            subtitle = when {
                !installed -> "Through the Discord app, which is not installed on this phone."
                c.discordOn -> "Your status shows from the next song, while the Discord app is signed in."
                else -> "Through the Discord app on this phone, signed in."
            },
            linkText = "Turn on",
            unlinkText = "Turn off",
            onLink = {
                try {
                    core.discordToggle(appId)
                } catch (e: Exception) {
                    Prefs.servicesNote = e.message ?: "Couldn't turn Discord on"
                }
                shown = core.connections()
            },
            onUnlink = {
                core.discordToggle("")
                Prefs.servicesNote = "Discord is off"
                shown = core.connections()
            },
        )
        }
    }
}

/** Opens Last.fm's approval page, then asks every few seconds whether the
 *  user approved there, for three minutes, as the desktop does. */
private fun linkLastfm(core: Core, context: android.content.Context, key: String, secret: String, refresh: () -> Unit) {
    Prefs.servicesNote = "Opening Last.fm"
    Prefs.scope.launch {
        val url = try {
            core.lastfmBegin(key, secret)
        } catch (e: Exception) {
            Prefs.servicesNote = e.message ?: "Couldn't reach Last.fm"
            return@launch
        }
        withContext(Dispatchers.Main) {
            runCatching {
                context.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(url)).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
            }
            Prefs.servicesNote = "Approve Tonearm in the browser page that opened. Tonearm connects by itself once you do."
        }
        val until = System.currentTimeMillis() + 180_000
        while (System.currentTimeMillis() < until) {
            delay(3000)
            if (!core.connections().lastfmWaiting) return@launch
            val user = core.lastfmFinish()
            if (user != null) {
                Prefs.servicesNote = "Last.fm is connected"
                withContext(Dispatchers.Main) { refresh() }
                return@launch
            }
        }
        core.lastfmCancel()
        Prefs.servicesNote = "Last.fm did not confirm in time. Press Connect to try again."
    }
}

// -------------------------------------------------------------- the parts

@Composable
internal fun Card(modifier: Modifier = Modifier, content: @Composable () -> Unit) {
    Box(modifier.fillMaxWidth().clip(Tonearm.panelShape).background(card)) { content() }
}

/** A row on Settings' first page: a page's icon and name, nothing under
 *  it. It has no subtitle to set, and the app's build refuses any other
 *  row or a subtitle in RootPage (app/build.gradle.kts). */
@Composable
private fun SettingsPageRow(title: String, icon: String? = null, @DrawableRes logo: Int? = null, onClick: () -> Unit) {
    SubpageRow(title = title, subtitle = "", icon = icon, logo = logo, onClick = onClick)
}

/** A row that opens a sub page: an icon tile (or a logo on its brand
 *  colour, or [leading] drawn in it), its title and a line under it, and
 *  an arrow, or [trailing] in its place (the sidebar's stealth switch). */
@Composable
internal fun SubpageRow(
    title: String,
    subtitle: String?,
    icon: String? = null,
    @DrawableRes logo: Int? = null,
    brand: Color? = null,
    leading: (@Composable () -> Unit)? = null,
    trailing: (@Composable () -> Unit)? = null,
    onClick: () -> Unit,
) {
    val press = remember { MutableInteractionSource() }
    val pressed by press.collectIsPressedAsState()
    Row(
        Modifier.fillMaxWidth().height(lineHeight(68)).clip(Tonearm.panelShape)
            .background(if (pressed) pressedCard else card)
            .clickable(interactionSource = press, indication = null, onClick = onClick)
            .padding(horizontal = 16.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        LogoTile(brand ?: Color(0x14FFFFFF)) {
            if (leading != null) {
                leading()
            } else if (logo != null) {
                LogoImage(logo)
            } else if (icon != null) {
                Icon(icon, role = IconRole.Control)
            }
        }
        Column(Modifier.weight(1f).padding(horizontal = 14.dp)) {
            // Alone, it may wrap: its room grows with the text size.
            Title(title, size = 16.sp, lines = if (subtitle?.isEmpty() == true) 2 else 1)
            // No line under it at all: the title alone, in the middle.
            if (subtitle?.isEmpty() == true) return@Column
            Spacer(Modifier.height(3.dp))
            // One height whether it is loading or loaded (a Dim line is
            // 1.3 times its size), so the title above never moves.
            val line = with(LocalDensity.current) { (14.sp * 1.3f).toDp() }
            Box(Modifier.height(line), contentAlignment = Alignment.CenterStart) {
                if (subtitle == null) TextSkeleton(0.55f, 14.dp) else Dim(subtitle, 14.sp)
            }
        }
        if (trailing != null) trailing() else Icon(Icons.right, role = IconRole.Small, tone = IconTone.Idle)
    }
}

/** The tile a settings row or heading leads with: a logo or icon on its
 *  brand colour. One size everywhere, so a logo opened from the
 *  Connections list stays the same size on its page. */
@Composable
internal fun LogoTile(background: Color, content: @Composable () -> Unit) {
    Box(
        Modifier.size(36.dp).clip(Tonearm.iconShape).background(background),
        contentAlignment = Alignment.Center,
    ) { content() }
}

/** A brand's logo, white, at the size it takes in a [LogoTile]. */
@Composable
internal fun LogoImage(@DrawableRes logo: Int) =
    Image(painterResource(logo), null, Modifier.size(20.dp), colorFilter = ColorFilter.tint(Color.White))

/** A settings card's heading: its brand's [LogoTile] and its name. */
@Composable
internal fun SectionHeading(title: String, @DrawableRes logo: Int, brand: Color) {
    Row(verticalAlignment = Alignment.CenterVertically) {
        LogoTile(brand) { LogoImage(logo) }
        Title(title, size = 16.sp, modifier = Modifier.padding(start = 14.dp))
    }
}

/** A group of settings on a card: a logo tile and title, a line about
 *  what it does, then its controls. */
@Composable
private fun Section(
    title: String,
    about: String,
    @DrawableRes logo: Int,
    brand: Color,
    content: @Composable ColumnScope.() -> Unit,
) {
    Card {
        Column(Modifier.padding(20.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
            SectionHeading(title, logo, brand)
            if (about.isNotEmpty()) {
                Text(about, color = Tonearm.dim, fontFamily = Tonearm.font, fontSize = 14.sp, lineHeight = 19.sp)
            }
            content()
        }
    }
}

/** A setting: its title and a line under it, its control on the right. */
@Composable
internal fun SettingRow(
    title: String,
    subtitle: String?,
    modifier: Modifier = Modifier,
    subtitleSkeleton: Boolean = false,
    control: @Composable () -> Unit,
) {
    WordsAndControl(modifier.padding(vertical = 4.dp), control) {
        Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Title(title, size = 16.sp, lines = 2)
            if (subtitleSkeleton) {
                Box(Modifier.height(19.dp), contentAlignment = Alignment.CenterStart) { TextSkeleton(0.8f, 14.dp) }
            } else if (!subtitle.isNullOrEmpty()) {
                Text(subtitle, color = Tonearm.dim, fontFamily = Tonearm.font, fontSize = 14.sp, lineHeight = 19.sp)
            }
        }
    }
}

/** [words] with what they are about at their right, or under them where a
 *  large text size would leave the words a sliver, or it would take more
 *  than [most] of the row. */
@Composable
internal fun WordsAndControl(modifier: Modifier = Modifier, control: @Composable () -> Unit, most: Float = 1f, words: @Composable () -> Unit) {
    Layout(listOf(words, { Box { control() } }), modifier.fillMaxWidth()) { (word, controls), room ->
        val button = controls.first().measure(room.copy(minWidth = 0, minHeight = 0))
        val under = button.width > room.maxWidth * (if (fontScale > 1.2f) 0.3f else most)
        val gap = (if (under) 10 else 16).dp.roundToPx()
        val wide = if (under) room.maxWidth else (room.maxWidth - button.width - gap).coerceAtLeast(0)
        val text = word.first().measure(Constraints(maxWidth = wide))
        val height = if (under) text.height + gap + button.height else maxOf(text.height, button.height)
        layout(room.maxWidth, height) {
            text.placeRelative(0, if (under) 0 else (height - text.height) / 2)
            button.placeRelative(if (under) 0 else room.maxWidth - button.width, if (under) height - button.height else (height - button.height) / 2)
        }
    }
}

/** The last row of a service card: whether it is linked, and the button
 *  that links or unlinks it. */
@Composable
private fun AccountRow(
    linked: Boolean,
    title: String,
    subtitle: String = "",
    linkText: String = "Connect",
    unlinkText: String = "Unlink account",
    // The line above it, parting it from the card's other rows. Off in a
    // card of its own.
    divider: Boolean = true,
    onLink: () -> Unit,
    onUnlink: () -> Unit,
) {
    Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
        if (divider) SheetLine()
        WordsAndControl(control = {
            if (linked) PillButton(unlinkText, danger = true, onClick = onUnlink)
            else PillButton(linkText, primary = true, onClick = onLink)
        }) {
            Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Box(Modifier.size(8.dp).clip(CircleShape).background(if (linked) Color(0xFF3BA55D) else Color(0x40FFFFFF)))
                    if (title.isEmpty()) {
                        Box(Modifier.padding(start = 8.dp).height(20.dp).width(140.dp), contentAlignment = Alignment.CenterStart) {
                            TextSkeleton(1f, 16.dp)
                        }
                    } else {
                        Title(title, size = 16.sp, lines = 2, modifier = Modifier.padding(start = 8.dp))
                    }
                }
                if (subtitle.isNotEmpty()) {
                    Text(subtitle, color = Tonearm.dim, fontFamily = Tonearm.font, fontSize = 14.sp, lineHeight = 19.sp)
                }
            }
        }
    }
}

@Composable
internal fun Field(value: String, onChange: (String) -> Unit, placeholder: String, secret: Boolean = false) {
    var focused by remember { mutableStateOf(false) }
    // While focused, the whole pill (and the button under it) is kept
    // in view, asked again as the keyboard slides up, so it ends clear of
    // the keyboard rather than half under it.
    val requester = remember { androidx.compose.foundation.relocation.BringIntoViewRequester() }
    val density = LocalDensity.current
    val keyboard = WindowInsets.ime.getBottom(density)
    var size by remember { mutableStateOf(androidx.compose.ui.unit.IntSize.Zero) }
    LaunchedEffect(focused, keyboard) {
        if (focused && size.height > 0) {
            val room = with(density) { 16.dp.toPx() }
            requester.bringIntoView(
                androidx.compose.ui.geometry.Rect(0f, -room, size.width.toFloat(), size.height + room * 4.5f),
            )
        }
    }
    Box(
        Modifier.fillMaxWidth().height(40.dp)
            .onSizeChanged { size = it }
            .bringIntoViewRequester(requester)
            .clip(Tonearm.fieldShape)
            .background(if (focused) Color(0x1CFFFFFF) else Color(0x10FFFFFF))
            .border(1.dp, if (focused) Color(0x40FFFFFF) else Color.Transparent, Tonearm.fieldShape)
            .padding(horizontal = 18.dp),
        contentAlignment = Alignment.CenterStart,
    ) {
        if (value.isEmpty()) Dim(placeholder, 14.sp)
        val state = rememberFieldText(value, onChange)
        val style = TextStyle(color = Tonearm.text, fontFamily = Tonearm.font, fontSize = 14.sp)
        val field = Modifier.fillMaxWidth().onFocusChanged { focused = it.isFocused }
        if (secret) {
            androidx.compose.foundation.text.BasicSecureTextField(
                state, field, textStyle = style, cursorBrush = SolidColor(Tonearm.accent),
            )
        } else {
            BasicTextField(
                state, field,
                textStyle = style,
                cursorBrush = SolidColor(Tonearm.accent),
                lineLimits = androidx.compose.foundation.text.input.TextFieldLineLimits.SingleLine,
            )
        }
    }
}

/**
 * An on or off setting: its title (and a line under it, if any) with a
 * switch at the end. A tap anywhere on the row flips it, with the system
 * switch's own feel.
 */
@Composable
internal fun SwitchSetting(
    title: String,
    on: Boolean,
    modifier: Modifier = Modifier,
    subtitle: String? = null,
    onToggle: (Boolean) -> Unit,
) {
    val haptics = LocalHapticFeedback.current
    val flip = { to: Boolean ->
        haptics.performHapticFeedback(if (to) HapticFeedbackType.ToggleOn else HapticFeedbackType.ToggleOff)
        onToggle(to)
    }
    val press = remember { MutableInteractionSource() }
    SettingRow(
        title,
        subtitle,
        modifier.clickable(interactionSource = press, indication = null) { flip(!on) },
    ) {
        ToggleSwitch(on) { flip(it) }
    }
}

/**
 * A setting whose first choice is Off and the rest are amounts: a switch
 * on its row, and, while it is on, a slider under it with a stop for each
 * amount. Turning it on again brings back the amount it had: [remembered]
 * (a choice index) is the one the core saved, for after leaving the page.
 */
@Composable
private fun SwitchedSlider(
    title: String,
    choices: Choices,
    remembered: Int,
    modifier: Modifier = Modifier,
    subtitle: String? = null,
    onPick: (Int) -> Unit,
) {
    var selected by remember(choices) { mutableIntStateOf(choices.selected.toInt()) }
    var last by remember(remembered) { mutableIntStateOf(remembered) }
    fun pick(i: Int) {
        if (i == selected) return
        // Turned off: the amount it had comes back when it is turned on.
        if (i == 0) last = selected
        selected = i
        onPick(i)
    }
    Column(modifier) {
        SwitchSetting(title, selected > 0, subtitle = subtitle) { pick(if (it) last else 0) }
        AnimatedVisibility(selected > 0) {
            StepSlider(choices.names.drop(1), (if (selected > 0) selected else last) - 1, Modifier.padding(top = 4.dp)) {
                pick(it + 1)
            }
        }
    }
}

/** A switch: the knob slides to the end and the track takes the accent when
 *  on. With no [onToggle], its row takes the taps. */
@Composable
internal fun ToggleSwitch(on: Boolean, onToggle: ((Boolean) -> Unit)?) {
    val knob by animateDpAsState(if (on) 21.dp else 3.dp, tween(150), label = "knob")
    val track by animateColorAsState(if (on) Tonearm.accent else Color(0x30FFFFFF), tween(150), label = "track")
    Box(
        Modifier.size(42.dp, 24.dp).clip(Tonearm.barShape).background(track)
            .then(if (onToggle == null) Modifier else Modifier.clickable { onToggle(!on) }),
        contentAlignment = Alignment.CenterStart,
    ) {
        Box(Modifier.offset(x = knob).size(18.dp).clip(CircleShape).background(Color.White))
    }
}

/**
 * A slider that stops at each of [labels], a dot marking each stop, and the
 * label nearest its knob at its right. Dragged, the knob stays under the
 * finger, ticking as it passes each stop, and settles on the nearest stop
 * once let go, which is then picked. A tap picks the stop nearest. A drag
 * up or down is left to the page, which scrolls.
 */
@Composable
internal fun StepSlider(labels: List<String>, value: Int, modifier: Modifier = Modifier, onPick: (Int) -> Unit) {
    val steps = (labels.size - 1).coerceAtLeast(1)
    var width by remember { mutableIntStateOf(1) }
    val radius = with(LocalDensity.current) { 9.dp.toPx() }
    val haptics = LocalHapticFeedback.current
    val current by rememberUpdatedState(value)
    val pick by rememberUpdatedState(onPick)
    val scope = rememberCoroutineScope()
    // Where the knob is, 0 to 1 along the track.
    val knob = remember { Animatable(value.toFloat() / steps) }
    // The stop nearest the finger while it is down, else null.
    var near by remember { mutableStateOf<Int?>(null) }
    LaunchedEffect(value, steps) {
        if (near == null) knob.animateTo(value.toFloat() / steps, tween(150))
    }
    fun fractionAt(x: Float) = ((x - radius) / (width - 2 * radius).coerceAtLeast(1f)).coerceIn(0f, 1f)
    fun follow(x: Float) {
        val f = fractionAt(x)
        scope.launch { knob.snapTo(f) }
        val stop = (f * steps).roundToInt()
        if (stop != near) haptics.performHapticFeedback(HapticFeedbackType.SegmentTick)
        near = stop
    }
    fun settle(stop: Int) {
        near = null
        scope.launch { knob.animateTo(stop.toFloat() / steps, tween(150)) }
        if (stop != current) pick(stop)
    }
    val shown = near ?: value
    val accent = Tonearm.accent
    val words = TextStyle(color = Tonearm.text, fontFamily = Tonearm.font, fontWeight = FontWeight.SemiBold, fontSize = 14.sp, textAlign = TextAlign.End)
    // As wide as the widest, so the track keeps its length from stop to stop.
    val measurer = rememberTextMeasurer()
    val widest = remember(labels, measurer) { labels.maxOfOrNull { measurer.measure(it, words).size.width } ?: 0 }
    val room = with(LocalDensity.current) { widest.toDp() }.coerceAtLeast(64.dp)
    Row(modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
        Canvas(
            Modifier.weight(1f).height(40.dp)
                .onSizeChanged { width = it.width }
                .pointerInput(steps) {
                    awaitEachGesture {
                        val down = awaitFirstDown(requireUnconsumed = false)
                        val drag = awaitHorizontalTouchSlopOrCancellation(down.id) { change, _ -> change.consume() }
                        if (drag == null) {
                            // Let go without moving: a tap. Taken by the page
                            // scrolling: nothing.
                            val up = currentEvent.changes.firstOrNull { it.id == down.id }
                            if (up != null && !up.pressed && !up.isConsumed) {
                                near = current
                                follow(up.position.x)
                                settle(near ?: current)
                            }
                        } else {
                            near = current
                            follow(drag.position.x)
                            val ended = horizontalDrag(drag.id) { change ->
                                follow(change.position.x)
                                change.consume()
                            }
                            settle(if (ended) near ?: current else current)
                        }
                    }
                },
        ) {
            val y = size.height / 2
            val left = radius
            val span = size.width - 2 * radius
            val thick = 4.dp.toPx()
            val at = knob.value
            drawLine(Color(0x24FFFFFF), Offset(left, y), Offset(left + span, y), thick, StrokeCap.Round)
            drawLine(accent, Offset(left, y), Offset(left + span * at, y), thick, StrokeCap.Round)
            for (i in 0..steps) {
                val f = i.toFloat() / steps
                drawCircle(
                    if (f <= at + 0.001f) Color(0xB0FFFFFF) else Color(0x50FFFFFF),
                    radius = 2.dp.toPx(),
                    center = Offset(left + span * f, y),
                )
            }
            drawCircle(Color.White, radius, Offset(left + span * at, y))
        }
        Text(
            labels.getOrElse(shown) { "" },
            style = words, maxLines = 1,
            modifier = Modifier.padding(start = 8.dp).width(room),
        )
    }
}

/** A pill with the choice and a chevron, for the mix editor; a tap opens
 *  [ChoicePicker]. Plain, it is just the choice and chevron, filling the row
 *  it is laid over so a tap anywhere on the row opens it. */
@Composable
internal fun ChoiceDropdown(
    title: String, options: List<String>, selectedIndex: Int, onPick: (Int) -> Unit,
    modifier: Modifier = Modifier, plain: Boolean = false,
    /** The button is at least this wide. */
    least: Dp = 140.dp,
    /** Opaque, for over a picture: the same lift as the see-through grey, on the surface. */
    solid: Boolean = false,
) {
    var selected by remember(title, options) { mutableIntStateOf(selectedIndex) }
    LaunchedEffect(selectedIndex) { selected = selectedIndex }
    var open by remember { mutableStateOf(false) }
    val press = remember { MutableInteractionSource() }
    val pressed by press.collectIsPressedAsState()
    var buttonWidth by remember { mutableIntStateOf(0) }
    val density = LocalDensity.current
    Box(modifier) {
        Row(
            (if (plain) Modifier.fillMaxSize() else Modifier.height(36.dp).widthIn(min = least).clip(Tonearm.iconShape)
                .background(
                    if (solid) (if (pressed || open) Color(0xFF343437) else Color(0xFF262629))
                    else if (pressed || open) Color(0x24FFFFFF) else Color(0x14FFFFFF),
                ))
                .clickable(interactionSource = press, indication = null) { open = true }
                .onSizeChanged { buttonWidth = it.width }
                .padding(start = 14.dp, end = if (plain) 16.dp else 10.dp),
            verticalAlignment = Alignment.CenterVertically,
            // As wide as its label, at least 140: the chevron at the end.
            horizontalArrangement = if (plain) Arrangement.End else Arrangement.SpaceBetween,
        ) {
            Text(
                options.getOrElse(selected) { "" },
                color = if (plain) Tonearm.dim else Tonearm.text, fontFamily = Tonearm.font, fontWeight = if (plain) FontWeight.Normal else FontWeight.SemiBold, fontSize = 14.sp,
                maxLines = 1, overflow = androidx.compose.ui.text.style.TextOverflow.Ellipsis,
                modifier = Modifier.widthIn(max = 150.dp),
            )
            Spacer(Modifier.width(10.dp))
            Icon(Icons.down, role = IconRole.Small, tone = IconTone.Idle)
        }
        if (open) {
            ChoicePicker(title, null, options, selected, onDismiss = { open = false }) {
                selected = it
                open = false
                onPick(it)
            }
        }
    }
}

/**
 * A setting with a few choices, as YouTube Music has them: its title, the
 * choice it has now on the line under it, and an arrow at the end. A tap
 * anywhere on the row opens [ChoicePicker], with [about] (what the setting
 * does) at its top.
 */
@Composable
private fun ChoiceSetting(
    title: String,
    about: String,
    choices: Choices,
    modifier: Modifier = Modifier,
    onPick: (Int) -> Unit,
) = ChoiceSetting(title, about, choices.names, choices.selected.toInt(), modifier, onPick = onPick)

@Composable
internal fun ChoiceSetting(
    title: String,
    about: String,
    options: List<String>,
    selectedIndex: Int,
    modifier: Modifier = Modifier,
    /** What each choice does, under its name. None, and they are names alone. */
    abouts: List<String> = emptyList(),
    /** Off, it is someone else's to change and only says its choice. */
    enabled: Boolean = true,
    onPick: (Int) -> Unit,
) {
    var selected by remember(title, options) { mutableIntStateOf(selectedIndex) }
    LaunchedEffect(selectedIndex) { selected = selectedIndex }
    var open by remember { mutableStateOf(false) }
    val press = remember { MutableInteractionSource() }
    val pressed by press.collectIsPressedAsState()
    Row(
        Modifier.fillMaxWidth()
            .background(if (pressed || open) Color(0x0DFFFFFF) else Color.Transparent)
            .clickable(interactionSource = press, indication = null, enabled = enabled) { open = true }
            .then(modifier),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Column(Modifier.weight(1f).padding(end = 16.dp), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Title(title, size = 16.sp, lines = 2)
            Text(
                options.getOrElse(selected) { "" },
                color = Tonearm.dim, fontFamily = Tonearm.font, fontSize = 14.sp, lineHeight = 19.sp,
            )
        }
        if (enabled) Icon(Icons.right, role = IconRole.Small, tone = IconTone.Idle)
    }
    if (open) {
        ChoicePicker(title, about, options, selected, abouts, onDismiss = { open = false }) {
            selected = it
            open = false
            onPick(it)
        }
    }
}

/**
 * The choices of a setting in a dialog over the page: its name, what it
 * does (when given), and a radio button for each choice. A tap picks one
 * and closes it; Cancel or a tap outside leaves it as it was.
 */
@Composable
internal fun ChoicePicker(
    title: String,
    about: String?,
    options: List<String>,
    selected: Int,
    abouts: List<String> = emptyList(),
    onDismiss: () -> Unit,
    onPick: (Int) -> Unit,
) {
    Dialog(onDismissRequest = onDismiss) {
        Column(
            Modifier.fillMaxWidth().clip(Tonearm.panelShape).background(Tonearm.raised)
                .border(1.dp, Tonearm.line, Tonearm.panelShape)
                .padding(top = 20.dp, bottom = 8.dp),
        ) {
            Title(title, size = 20.sp, weight = FontWeight.Bold, modifier = Modifier.padding(horizontal = 24.dp))
            // All but the name and Cancel scrolls, so both stay in reach on a
            // small screen, or one on its side.
            Column(Modifier.weight(1f, fill = false).heightIn(max = 520.dp).verticalScroll(rememberScrollState())) {
                if (!about.isNullOrEmpty()) {
                    Text(
                        about, color = Tonearm.dim, fontFamily = Tonearm.font, fontSize = 14.sp, lineHeight = 19.sp,
                        modifier = Modifier.padding(start = 24.dp, end = 24.dp, top = 8.dp),
                    )
                }
                Spacer(Modifier.height(12.dp))
                options.forEachIndexed { i, name ->
                    val on = i == selected
                    Row(
                        Modifier.fillMaxWidth().heightIn(min = 52.dp).clickable { onPick(i) }.padding(horizontal = 24.dp, vertical = 8.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        // A radio button: a ring, filled in the middle when picked.
                        Box(
                            Modifier.size(20.dp).border(2.dp, if (on) Tonearm.accent else Tonearm.dim, CircleShape),
                            contentAlignment = Alignment.Center,
                        ) {
                            if (on) Box(Modifier.size(10.dp).clip(CircleShape).background(Tonearm.accent))
                        }
                        Column(Modifier.padding(start = 18.dp)) {
                            Text(
                                name, color = Tonearm.text, fontFamily = Tonearm.font,
                                fontWeight = if (on) FontWeight.SemiBold else FontWeight.Normal, fontSize = 16.sp,
                            )
                            abouts.getOrNull(i)?.let { Dim(it, 13.sp, lines = 3) }
                        }
                    }
                }
            }
            Row(Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 4.dp), horizontalArrangement = Arrangement.End) {
                Text(
                    "Cancel", color = Tonearm.accent, fontFamily = Tonearm.font, fontWeight = FontWeight.SemiBold, fontSize = 15.sp,
                    modifier = Modifier.clip(Tonearm.iconShape).clickable(onClick = onDismiss)
                        .padding(horizontal = 14.dp, vertical = 10.dp),
                )
            }
        }
    }
}
