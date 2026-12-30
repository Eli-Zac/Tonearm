package app.tonearm

import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.EnterExitState
import androidx.compose.animation.EnterTransition
import androidx.compose.animation.ExitTransition
import androidx.compose.animation.core.CubicBezierEasing
import androidx.compose.animation.core.FastOutSlowInEasing
import androidx.compose.animation.core.tween
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.draw.shadow
import androidx.compose.animation.slideInVertically
import androidx.compose.animation.slideOutVertically
import androidx.compose.foundation.LocalOverscrollFactory
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicText
import androidx.compose.foundation.text.TextAutoSize
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.input.TextFieldLineLimits
import androidx.compose.foundation.text.input.setTextAndPlaceCursorAtEnd
import androidx.compose.foundation.text.KeyboardOptions
import android.os.SystemClock
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.saveable.rememberSaveableStateHolder
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.foundation.border
import androidx.media3.session.MediaController
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import uniffi.tonearm_android.Blank
import uniffi.tonearm_android.CastState
import uniffi.tonearm_android.Item
import uniffi.tonearm_android.CollabInvite
import uniffi.tonearm_android.InviteOpened
import uniffi.tonearm_android.SleepTimer
import uniffi.tonearm_android.Suggestions
import uniffi.tonearm_android.isLibraryPage
import uniffi.tonearm_android.isNetworkFailure
import uniffi.tonearm_android.playingFromHome
import uniffi.tonearm_android.playingFromItem
import uniffi.tonearm_android.playingFromLibrary
import uniffi.tonearm_android.playingFromPage
import uniffi.tonearm_android.playingFromSearch
import uniffi.tonearm_android.Tonearm as Core

enum class Tab(val label: String, val glyph: String) {
    Home("Home", Icons.home),
    Explore("Explore", Icons.explore),
    Library("Library", Icons.library),
    Search("Search", Icons.search),
}

/** A page opened from a tab, over it: an album, artist or playlist. */
data class Route(val id: String, val params: String?, val title: String)

/** Where a tab's own top keeps what it remembers while out of sight. */
private fun rootKey(tab: Tab) = "tab:${tab.name}"

/** The app's own pages, which are not music. */
private val OWN_ROUTES = setOf(FRIENDS_ROUTE, PROFILE_ROUTE, LISTENING_ROUTE, DOWNLOADS_ROUTE)

/** What a tab shows, `at` pages deep: the page there, or its own top. */
private data class Place(val tab: Tab, val at: Int, val route: Route?) {
    val key get() = if (route == null) rootKey(tab) else pageKey(tab, at, route)
}

/** Where the page `i` deep in a tab's stack keeps it. */
private fun pageKey(tab: Tab, i: Int, route: Route) = "page:${tab.name}:$i:${route.id}:${route.params}"

/**
 * The app: a tab, with the pages opened from it stacked over it, the song
 * playing above the tabs, and Now Playing over it all. Each tab keeps its
 * own stack, so going back to a tab finds it where it was left.
 */
@Composable
fun App(core: Core, controller: MediaController?, onNetworkNeeded: () -> Unit) {
    val scope = rememberCoroutineScope()
    var tab by remember { mutableStateOf(Tab.Home) }
    // The tabs gone through, so Back from one goes to the tab before it,
    // not always Home. Each tab once, the latest last.
    val tabsBefore = remember { mutableStateListOf<Tab>() }
    fun goTab(to: Tab) {
        if (to == tab) return
        tabsBefore.remove(tab)
        tabsBefore.remove(to)
        tabsBefore.add(tab)
        tab = to
    }
    val stacks = remember { Tab.entries.associateWith { mutableStateListOf<Route>() } }
    // What each tab's top and each page under another remember (a search
    // typed, the tab picked, how far a list was scrolled), kept while they
    // are out of sight, so Back finds the page as it was left.
    val kept = rememberSaveableStateHolder()
    val keptKeys = remember { mutableSetOf<String>() }
    var nowPlayingOpen by remember { mutableStateOf(false) }
    // Whether Now Playing last left by being swiped off; reset as it opens.
    var swipedAway by remember { mutableStateOf(false) }
    val focus = LocalFocusManager.current
    val keyboard = LocalSoftwareKeyboardController.current
    LaunchedEffect(nowPlayingOpen) {
        if (!nowPlayingOpen) return@LaunchedEffect
        swipedAway = false
        // A search box under it that kept the cursor would bring the
        // keyboard back over it.
        focus.clearFocus(force = true)
        // Last: Android 8 gives the box the cursor back, and the keyboard.
        keyboard?.hide()
    }
    // What Now Playing shows above the song: the cover or the lyrics.
    var panel by rememberSaveable { mutableStateOf(Panel.Cover) }
    // The queue's sheet over Now Playing, and its Party header's state,
    // kept while the sheet comes and goes.
    var queueOpen by remember { mutableStateOf(false) }
    val partyUi = remember(core) { PartyUi() }
    LaunchedEffect(nowPlayingOpen) { if (!nowPlayingOpen) queueOpen = false }
    var toast by remember { mutableStateOf<String?>(null) }
    var toastAction by remember { mutableStateOf<ToastAction?>(null) }
    // The item whose menu is open, from a long press.
    var menuItem by remember { mutableStateOf<MenuRequest?>(null) }
    // The Devices sheet, from Now Playing's cast button, and what the core
    // knows of the Cast devices: read every second, along with the notes
    // it leaves (a device that stopped playing).
    var castOpen by remember { mutableStateOf(false) }
    var cast by remember { mutableStateOf<CastState?>(null) }
    // Tonearm Connect, for the Devices sheet.
    var connect by remember { mutableStateOf<uniffi.tonearm_android.ConnectView?>(null) }
    // The sleep timer's sheet, from Now Playing's moon, and the timer as
    // the core has it: read every second with the cast, saying once when
    // it has stopped the music.
    var sleepOpen by remember { mutableStateOf(false) }
    var sleepLengthOpen by remember { mutableStateOf(false) }
    // A song waiting for the playlist New playlist is making, from Add to
    // playlist (the sheet's song is SaveTo.open).
    var saveIntoNew by remember { mutableStateOf<Item?>(null) }
    // Library's New sheet, and the name it asks for.
    var newOpen by remember { mutableStateOf(false) }
    var namingPlaylist by remember { mutableStateOf(false) }
    // New > Collaborative playlist: the dialog opens with Collaborate on.
    var namingCollab by remember { mutableStateOf(false) }
    // A collaborative playlist's Collaborate sheet.
    var collabOpen by remember { mutableStateOf<CollabRequest?>(null) }
    // Edit playlist, for the user's own playlist: its page's header.
    var editOpen by remember { mutableStateOf<uniffi.tonearm_android.Header?>(null) }
    // A sheet with a text box, closing: its box lets go of the focus at
    // once. Left focused while the sheet slid away, Android kept the
    // cursor's handle on screen after the box was gone, until the app was
    // left and opened again.
    val typing = editOpen != null || newOpen
    LaunchedEffect(typing) {
        if (!typing) focus.clearFocus(force = true)
    }
    // New > Mix: pick artists, then the mix plays.
    var artistMixOpen by remember { mutableStateOf(false) }
    // The page last opened from Now playing, which comes back if there is none.
    var overPlaying by remember { mutableStateOf<Route?>(null) }
    // The search whose results (or suggestions) Search shows, if any.
    var searchedWords by remember { mutableStateOf<String?>(null) }
    // An invite from a link, asking Join or Decline.
    var invite by remember { mutableStateOf<Pair<CollabInvite, InviteOpened>?>(null) }
    var inviteBusy by remember { mutableStateOf(false) }
    var sleep by remember { mutableStateOf<SleepTimer?>(null) }
    var mixEdit by remember { mutableStateOf<Pair<Item, Item>?>(null) }
    val context = LocalContext.current
    // The user's own playlists, for their pages' pen while they load: the
    // ones kept from last time at once, then the account's list.
    remember { OwnPlaylists.load(context) }
    LaunchedEffect(core) {
        withContext(Dispatchers.IO) { runCatching { core.ownPlaylists() }.getOrNull() }?.let { OwnPlaylists.replace(it) }
    }
    // A song's menu "Save to file…": Android's save screen, then the song,
    // tagged, written where it says (fetched first if it isn't on the phone).
    val saveLauncher = rememberLauncherForActivityResult(ActivityResultContracts.CreateDocument("audio/mp4")) { uri ->
        val item = SongSaver.picked
        SongSaver.picked = null
        if (uri == null || item == null) return@rememberLauncherForActivityResult
        toast = "Saving ${item.title}…"
        scope.launch {
            val result = withContext(Dispatchers.IO) {
                runCatching {
                    val temp = java.io.File(context.cacheDir, "save-to-file.m4a")
                    try {
                        core.saveSongToFile(item, temp.path)
                        val out = context.contentResolver.openOutputStream(uri, "wt")
                            ?: error("Couldn't open the file")
                        out.use { o -> temp.inputStream().use { it.copyTo(o) } }
                    } finally {
                        temp.delete()
                    }
                }.onFailure {
                    // The empty file the save screen made goes again.
                    runCatching { android.provider.DocumentsContract.deleteDocument(context.contentResolver, uri) }
                }
            }
            toast = result.fold({ "Saved ${item.title}" }, { "Couldn't save ${item.title}: ${it.message}" })
        }
    }
    val savePending = SongSaver.pending
    LaunchedEffect(savePending) {
        val item = savePending ?: return@LaunchedEffect
        SongSaver.pending = null
        SongSaver.picked = item
        saveLauncher.launch(core.songFileName(item))
    }
    // The page to sign in to Tonearm on, from a sheet that needs it.
    val toTonearmAccount = {
        nowPlayingOpen = false
        stacks.getValue(tab).add(Route(SettingsPages.tonearm, null, ""))
        Unit
    }
    // A friend link or a Friends notification opened the app: Friends, on Home.
    val friendsOpen = FriendLinks.open
    LaunchedEffect(friendsOpen) {
        if (!friendsOpen) return@LaunchedEffect
        FriendLinks.open = false
        nowPlayingOpen = false
        goTab(Tab.Home)
        val home = stacks.getValue(Tab.Home)
        if (home.lastOrNull()?.id != FRIENDS_ROUTE) home.add(Route(FRIENDS_ROUTE, null, "Friends"))
    }
    // A Party link opened the app: look at it, and ask before joining.
    val linked = PartyLinks.pending
    LaunchedEffect(linked) {
        if (linked == null) return@LaunchedEffect
        PartyLinks.pending = null
        partyUi.ask(core, linked) { toast = it }
    }
    // An invite to a collaborative playlist opened or shared to the app,
    // or pasted in search: its invite, or the playlist when there is
    // nothing to join (the user's own, or one they are in).
    val inviteLink = InviteLinks.pending
    LaunchedEffect(inviteLink) {
        if (inviteLink == null) return@LaunchedEffect
        // Clearing it restarts this effect, so the work goes on in the
        // screen's own scope rather than being cancelled with it.
        InviteLinks.pending = null
        scope.launch { try {
            val opened = withContext(Dispatchers.IO) { core.openInvite(inviteLink) }
            val asked = opened.invite
            if (asked != null) {
                invite = asked to opened
            } else {
                nowPlayingOpen = false
                goTab(Tab.Library)
                stacks.getValue(Tab.Library).add(Route(opened.browseId, opened.params, ""))
            }
        } catch (e: kotlinx.coroutines.CancellationException) {
            throw e
        } catch (e: Exception) {
            toast = e.message ?: "Couldn't open that link"
        } }
    }
    // The Auto mix just heard, for a developer account's one-tap rating.
    var rateMix by remember { mutableStateOf<String?>(null) }
    LaunchedEffect(Unit) {
        // Whether the account is a developer's, which ratings need.
        withContext(Dispatchers.IO) { runCatching { core.mixDeveloper() } }
    }
    LaunchedEffect(Unit) {
        while (true) {
            withContext(Dispatchers.IO) {
                runCatching { core.castState() }.getOrNull()?.let { cast = it }
                runCatching { core.connectView() }.getOrNull()?.let { connect = it }
                runCatching { core.takeCastNote() }.getOrNull()?.let { toast = it }
                // "Sam added Guide Light", "The host ended the Party".
                runCatching { core.partyNotes() }.getOrNull()?.lastOrNull()?.let { toast = it }
                // Karaoke's big lyrics, from under the sheet it was picked in.
                if (runCatching { core.partyOpensLyrics() }.getOrDefault(false)) {
                    partyUi.sheet = false
                    queueOpen = false
                    panel = Panel.Lyrics
                    nowPlayingOpen = true
                }
                Stealth.refresh(core)
                runCatching { core.takeStealthNote() }.getOrNull()?.let { toast = it }
                if (runCatching { core.takeQueueReplaced() }.getOrDefault(false)) {
                    val said = "Queue replaced"
                    toastAction = ToastAction(said, "Undo") {
                        toast = null
                        scope.launch(Dispatchers.IO) { core.putQueueBack() }
                    }
                    toast = said
                }
                rateMix = runCatching { core.mixAsking() }.getOrNull()
                // Another device changed Quick access or other synced settings.
                if (runCatching { core.takeSyncWanted() }.getOrDefault(false)) Prefs.syncSoon(core, 0)
                runCatching { core.sleepTimer() }.getOrNull()?.let { now ->
                    val before = sleep
                    if (before != null && now.stops > before.stops) toast = "Sleep timer stopped the music"
                    sleep = now
                }
            }
            delay(1000)
        }
    }
    // A newer release on the GitHub releases page: looked for at start, and
    // a dialog tells of it with its notes. Remind me later shows it again the
    // next time the app opens.
    val appContext = LocalContext.current.applicationContext
    LaunchedEffect(Unit) {
        withContext(Dispatchers.IO) { Updater.check(core, appContext) }
        if (Updater.announce != null) {
            Updater.prompt = true
            Updater.announce = null
        }
    }
    UpdateDialog(core)
    // The shared settings follow the Tonearm account: now, then every few
    // minutes. After the first sync the pins' covers are brought up to date,
    // one after the other so the two never write Quick access at once.
    LaunchedEffect(Unit) {
        withContext(Dispatchers.IO) {
            val keys = runCatching { core.syncSettings() }.getOrDefault(emptyList())
            if (keys.isNotEmpty()) {
                withContext(Dispatchers.Main) {
                    Prefs.changed()
                    Season.refresh(core)
                    MixSaves.afterSync(keys)
                    if (QuickAccess.syncedIn(keys)) QuickAccess.changed()
                }
            }
            YouTubeAsk.check(core)
            if (runCatching { core.refreshQuickAccess() }.getOrDefault(false)) {
                QuickAccess.changed()
                Prefs.syncSoon(core)
            }
        }
        while (true) {
            delay(5 * 60_000L)
            Prefs.syncSoon(core, wait = 0)
        }
    }
    // Bumped when something is saved to the library or an artist followed,
    // so the library's pages load again and show it.
    var libraryEpoch by remember { mutableIntStateOf(0) }
    val now = rememberNowPlaying(controller, core)
    // A mix preview on its way: its first song, and when the core was
    // given it (0 while it waits for analyses). See `Actions.mixStarting`.
    var mixStarting by remember { mutableStateOf<String?>(null) }
    var mixStartedAt by remember { mutableLongStateOf(0L) }
    val nowRef = rememberUpdatedState(now)
    LaunchedEffect(mixStarting) {
        val song = mixStarting ?: return@LaunchedEffect
        val tapped = SystemClock.elapsedRealtime()
        while (mixStarting == song) {
            delay(150)
            val clock = SystemClock.elapsedRealtime()
            val given = mixStartedAt
            // The old song can read as playing a moment after the switch.
            val heard = given > 0 && clock - given > 300 && nowRef.value?.let { it.id == song && it.playing && !it.loading } == true
            val gaveUp = (given > 0 && clock - given > 20_000) || clock - tapped > 90_000
            if (heard || gaveUp) mixStarting = null
        }
    }
    // For the bars over the playing song's art in every list (`PlayingArt`).
    PlayState.running = now?.playing == true
    PlayState.loading = now?.playing == true && now.loading
    // Which card or page the queue came from, for their play buttons.
    LaunchedEffect(now?.queueVersion, now?.id) {
        PlayState.from = withContext(Dispatchers.IO) { core.playingFrom()?.key.orEmpty() }
    }
    // A play button spins until its list is heard, or a new song is (a
    // play that went to a Party or another device), or for 20 s at most.
    LaunchedEffect(PlayState.starting) {
        val key = PlayState.starting
        if (key.isEmpty()) return@LaunchedEffect
        val tapped = SystemClock.elapsedRealtime()
        val before = nowRef.value?.id
        while (PlayState.starting == key) {
            delay(150)
            val n = nowRef.value
            val heard = n != null && n.playing && !n.loading && (PlayState.from == key || n.id != before)
            if (heard || SystemClock.elapsedRealtime() - tapped > 20_000) PlayState.starting = ""
        }
    }
    val playingId = now?.let { controller?.currentMediaItem?.mediaId }
    val playingRef = rememberUpdatedState(playingId)
    // Whether the song playing is liked: null until YouTube Music says.
    // Shared with the notification's, the car's and the watch's heart.
    val liked = LikeState.of(playingId)
    LaunchedEffect(playingId) {
        val id = playingId ?: return@LaunchedEffect
        withContext(Dispatchers.IO) { LikeState.load(core, id) }
    }
    // Whether it is in any of the user's playlists, for the mini player's
    // tick: read for each song, and again once Add to playlist closes.
    // Kept with the song it is about, as the player drops out for a moment
    // when the app is come back to; a read that fails is tried again.
    var readListed by remember { mutableStateOf<Pair<String, Boolean>?>(null) }
    val picking = SaveTo.open != null
    LaunchedEffect(playingId, picking) {
        val id = playingId ?: return@LaunchedEffect
        if (picking) return@LaunchedEffect
        while (true) {
            val read = withContext(Dispatchers.IO) { core.inAPlaylist(id) }
            if (read != null) {
                readListed = id to read
                break
            }
            delay(15_000)
        }
    }
    // Or found by Add to playlist, in a playlist of either service.
    val listed = readListed?.let { (id, read) -> read && id == playingId } == true || playingId?.let { SaveTo.held[it] } == true
    // The heart: fills at once, and goes back if YouTube Music says no.
    fun flipLike() {
        val id = playingId ?: return
        scope.launch {
            val failure = withContext(Dispatchers.IO) { LikeState.flip(core, id) }
            if (failure != null) toast = failure.message ?: "Couldn't change the like"
        }
    }

    // A song that can't play while signed out: YouTube wants a sign in
    // before it gives out streams on many networks, so offer one.
    // Asked once per failed song, and never over the sign-in page itself:
    // coming back from another app (a password manager, say) reads the
    // same failure again.
    var needsSignIn by remember { mutableStateOf(false) }
    var answeredFor by rememberSaveable { mutableStateOf<String?>(null) }
    val failed = now?.error?.let { "${now.id}:$it" }
    LaunchedEffect(failed) {
        val signingIn = stacks.values.any { it.lastOrNull()?.id == SettingsPages.signIn }
        needsSignIn = failed != null && failed != answeredFor && !signingIn && !core.signedIn() &&
            now.error.contains("sign in") == true
    }

    // What is saved on the phone, for every row and header that marks it;
    // what finishes or fails shows as a toast.
    val downloads = rememberDownloads(core) { toast = it }

    LaunchedEffect(toast, toastAction) {
        // A failure for want of a connection says so in plain words,
        // never as the network library's own message.
        toast?.let {
            if (!Connection.online && isNetworkFailure(it)) {
                val plain = OFFLINE
                if (it != plain) {
                    toast = plain
                    return@LaunchedEffect
                }
            }
        }
        if (toast != null) {
            // Longer with a button, so there is time to press it.
            delay(if (toast == toastAction?.text) 6000L else 3500L)
            toast = null
        }
    }

    // Starting something opens Now Playing on the song itself, never on
    // the lyrics or queue left open last time. A pick that only joins a
    // Party's queue (`waits`) leaves the screen as it is.
    fun openForPlay(waits: Boolean = core.partyPicksWait()) {
        if (waits) return
        panel = Panel.Cover
        nowPlayingOpen = true
    }

    // Where a play starts, for Now playing's "Playing from" line: the page
    // on top, the search's results, or Home or the library themselves.
    fun playingFromHere(): uniffi.tonearm_android.PlayingFrom? {
        val top = stacks.getValue(tab).lastOrNull()
        if (top != null) return playingFromPage(top.id, top.title)
        return when (tab) {
            Tab.Search -> searchedWords?.let { playingFromSearch(it) }
            Tab.Home -> playingFromHome()
            Tab.Library -> playingFromLibrary()
            else -> null
        }
    }

    // What the Party asks, over everything.
    fun askParty(ask: uniffi.tonearm_android.PartyAsk?) {
        ask ?: return
        Choices.open = ChoiceRequest(ask.title, ask.options, null) { i ->
            scope.launch(Dispatchers.IO) { core.partyPicked(i.toUInt()) }
        }
    }

    // Every play runs the core off the main thread, and says why if it fails.
    // `from` is the "Playing from" line it brings, said just before.
    // `onStarted` is for a play that may not start: Now playing opens then.
    fun runPlay(
        from: uniffi.tonearm_android.PlayingFrom? = playingFromHere(),
        waits: Boolean = core.partyPicksWait(),
        onStarted: () -> Unit = {},
        call: () -> Unit,
    ) {
        PlayState.starting = if (waits) "" else from?.key.orEmpty()
        scope.launch {
            try {
                withContext(Dispatchers.IO) {
                    core.playingFromNext(from)
                    call()
                }
                onStarted()
                askParty(core.takePartyAsk())
            } catch (e: Exception) {
                PlayState.starting = ""
                toast = e.message ?: "Couldn't play that"
            }
        }
    }

    fun startDj(call: () -> Unit) {
        LiveDj.open = false
        core.djGettingReady()?.let { toast = it }
        runPlay(playingFromPage(DJ_LIVE, "Tonearm DJ"), waits = false, onStarted = { openForPlay(waits = false) }, call = call)
    }

    // One object for good, reading what changes as state: a new one with
    // each step of a song starting drew the whole page under Now Playing
    // again while it slid up.
    val actions = remember(core, controller) { object : Actions {
        override fun open(id: String, params: String?, title: String) {
            if (id == DJ_LIVE) {
                LiveDj.open = true
                return
            }
            stacks.getValue(tab).add(Route(id, params, title))
        }
        override fun browse(id: String, params: String?) = runCatching { core.browse(id, params) }.getOrNull()
        override fun likedCount(page: String) = runCatching { core.likedCount(page) }.getOrNull()
        // A song tapped opens Now Playing; it fills in as the song loads.
        override fun playList(items: List<Item>, index: Int, all: Boolean) {
            val waits = core.partyPicksWait()
            openForPlay(waits)
            runPlay(waits = waits) { core.playList(items, index.toUInt(), all) }
        }
        override fun playListFromPlaylist(items: List<Item>, index: Int, playlistId: String, all: Boolean) {
            val waits = core.partyPicksWait()
            openForPlay(waits)
            runPlay(waits = waits) { core.playListFromPlaylist(items, index.toUInt(), playlistId, all) }
        }
        override fun followOrder(items: List<Item>) {
            scope.launch(Dispatchers.IO) { core.followOrder(items) }
        }
        // Now Playing opens once the song is found: it may not be there.
        override fun spotifyPlay(id: String, index: Int?, shuffle: Boolean) {
            val from = playingFromHere()
            val waits = core.partyPicksWait()
            scope.launch {
                try {
                    withContext(Dispatchers.IO) {
                        core.playingFromNext(from)
                        core.spotifyPlay(id, index?.toUInt(), shuffle)
                    }
                    if (waits) PlayState.starting = ""
                    openForPlay(waits)
                    askParty(core.takePartyAsk())
                } catch (e: Exception) {
                    toast = e.message ?: "Couldn't play that"
                }
            }
        }
        override fun spotifyMatches(id: String, seen: UInt) = core.spotifyMatches(id, seen)
        // A song card on a page or in search plays from there; on Home or
        // the library, from its radio.
        override fun playRadio(item: Item) {
            openForPlay()
            val onPage = stacks.getValue(tab).isNotEmpty() || tab == Tab.Search
            runPlay(if (onPage) playingFromHere() else playingFromItem(item)) { core.playRadio(item) }
        }
        // Anything starting to play opens Now Playing too. A card's own
        // play button plays the card: its album, playlist or artist.
        override fun playItem(item: Item) {
            if (item.browseId == DJ_LIVE) {
                // Signed out, the picker says it needs an account.
                if (core.djChoices().open) startDj { core.playItem(item) } else LiveDj.open = true
                return
            }
            if (item.videoId != null) return playRadio(item)
            val waits = core.partyPicksWait()
            openForPlay(waits)
            runPlay(playingFromItem(item) ?: playingFromHere(), waits) { core.playItem(item) }
        }
        override fun playWatch(item: Item) {
            val waits = core.partyPicksWait()
            openForPlay(waits)
            runPlay(waits = waits) { core.playWatch(item) }
        }
        override fun menu(item: Item) {
            if (item.videoId == null && item.browseId == null && item.playlistId == null) return
            // On the library or one of its lists, artists are followed.
            val top = stacks.getValue(tab).lastOrNull()
            val inLibrary = if (top != null) isLibraryPage(top.id) else tab == Tab.Library
            // The page's own menu, from its dots: Open would go nowhere.
            val onPage = top != null && item.videoId == null &&
                // An artist's page opened by its library id is the same page.
                (item.browseId == top.id || "MPLA${item.browseId}" == top.id)
            menuItem = MenuRequest(item, inLibrary, onPage, top?.id)
        }
        override fun cardMenu(item: Item) {
            menu(item)
            menuItem = menuItem?.copy(onCard = true)
        }
        override fun pageMenu(item: Item, followed: Boolean) {
            menu(item)
            // The core offers Unfollow where artists are followed, as it
            // does on the library.
            // From the page's own dots, so Open would go nowhere, even
            // when the page was opened by another of the artist's ids.
            menuItem = menuItem?.copy(inLibrary = followed, onPage = true)
        }
        override val signedIn: Boolean get() = core.signedIn()
        override val playing: String? get() = playingRef.value
        override val playingNow: Boolean get() = nowRef.value?.playing == true
        override fun togglePlay() {
            controller?.let { if (it.isPlaying) it.pause() else it.play() }
        }
        override fun movingPages(): Boolean = core.movingPages()
        override fun albumMotion(album: String, artist: String, firstSong: String): String? =
            if (core.movingPages()) core.albumMotion(album, artist, firstSong) else null
        override fun artistMotion(id: String, name: String, songs: List<Item>): String? =
            if (core.movingPages()) core.artistMotion(id, name, songs) else null
        // As the menu's save and follow: a note saying what happened, and
        // the library's pages load again.
        fun libraryCall(call: () -> String) {
            scope.launch {
                try {
                    withContext(Dispatchers.IO) { call() }.takeIf { it.isNotEmpty() }?.let { toast = it }
                    libraryEpoch++
                } catch (e: Exception) {
                    Undone.count++
                    toast = e.message ?: "That didn't work"
                }
            }
        }
        override fun setSaved(playlistId: String, save: Boolean, title: String) =
            libraryCall { core.setSaved(playlistId, save, title) }
        override fun playlistMixEnabled(playlistId: String) = core.playlistMixEnabled(playlistId)
        override fun playlistMixes(pageId: String) = core.playlistMixes(pageId)
        override fun setPlaylistMix(playlistId: String, on: Boolean, onComplete: () -> Unit) {
            scope.launch {
                try {
                    withContext(Dispatchers.IO) { core.setPlaylistMix(playlistId, on) }
                    onComplete()
                    Prefs.syncSoon(core)
                } catch (e: Exception) {
                    toast = e.message ?: "Couldn't change mix mode"
                }
            }
        }
        override fun mixRows(playlistId: String, songs: List<Item>) = core.mixRows(playlistId, songs)
        override fun analysisVersion() = core.analysisVersion()
        override fun editMix(from: Item, to: Item) { mixEdit = from to to }
        override val mixStarting: String? get() = mixStarting
        override fun previewMix(from: Item, to: Item, rest: List<Item>) {
            mixStarting = from.videoId
            mixStartedAt = 0L
            scope.launch {
                try {
                    if (!withContext(Dispatchers.IO) { core.mixAnalysed(from, to) }) {
                        toast = "Getting the mix ready"
                    }
                    withContext(Dispatchers.IO) {
                        val editor = core.mixEditor(from, to)
                        core.previewTransition(from, to, editor.settings, rest)
                    }
                    if (mixStarting == from.videoId) mixStartedAt = SystemClock.elapsedRealtime()
                } catch (e: Exception) {
                    if (mixStarting == from.videoId) mixStarting = null
                    toast = e.message ?: "Couldn't play the transition"
                }
            }
        }
        override fun follow(channelId: String, follow: Boolean, name: String) =
            libraryCall { core.follow(channelId, follow, name) }
        override fun notify(text: String) { toast = text }
        override fun recommended(songs: List<String>, shown: List<String>) = core.recommended(songs, shown)
        // A playlist changed here: shows on its page at once if open, and
        // its kept page loads again when next opened.
        override fun addToPlaylistNow(playlistId: String, item: Item) {
            PlaylistAdds.added(playlistId, item, core.addToPlaylist(playlistId, item))
        }
        override fun addToQueue(item: Item) {
            scope.launch {
                try {
                    withContext(Dispatchers.IO) { core.addToQueue(item) }.takeIf { it.isNotEmpty() }?.let { toast = it }
                } catch (e: Exception) {
                    toast = e.message ?: "Couldn't add that to the queue"
                }
            }
        }
        override fun removeFromPlaylist(playlistId: String, item: Item): String =
            core.removeFromPlaylist(playlistId, item).also { PageCache.forgetPlaylist(playlistId) }
        override fun reorderPlaylist(playlistId: String, before: List<String>, after: List<String>) {
            core.reorderPlaylist(playlistId, before, after)
            PageCache.forgetPlaylist(playlistId)
        }
        override fun opened(item: Item) {
            scope.launch(Dispatchers.IO) { runCatching { core.rememberOpen(item) } }
        }
        // Says what was queued; the toast when it lands comes from the core.
        fun downloadCall(call: () -> String) {
            scope.launch {
                try {
                    toast = withContext(Dispatchers.IO) { call() }
                } catch (e: Exception) {
                    toast = e.message ?: "Couldn't download that"
                }
            }
        }
        override fun collaborate(playlistId: String, title: String) { collabOpen = CollabRequest(playlistId, title) }
        override fun editPlaylist(header: uniffi.tonearm_android.Header) { editOpen = header }
        override fun download(items: List<Item>) = downloadCall { core.download(items) }
        override fun downloadCollection(item: Item) = downloadCall { core.downloadCollection(item) }
        override fun removeDownloads(videoIds: List<String>) = downloadCall { core.removeDownloads(videoIds) }
        override fun removeDownloadList(pageId: String) = downloadCall { core.removeDownloadList(pageId) }
    } }

    // What a song's menu does, through the app.
    val host = object : MenuHost {
        override fun run(call: () -> String?) {
            scope.launch {
                try {
                    withContext(Dispatchers.IO) { call() }?.takeIf { it.isNotEmpty() }?.let { toast = it }
                } catch (e: Exception) {
                    toast = e.message ?: "That didn't work"
                }
            }
        }
        override fun play(from: uniffi.tonearm_android.PlayingFrom?, call: () -> Unit) {
            val waits = core.partyPicksWait()
            openForPlay(waits)
            runPlay(from, waits, call = call)
        }
        override fun open(id: String, title: String, params: String?) {
            if (id == DJ_LIVE) return actions.open(id, params, title)
            val route = Route(id, params, title)
            overPlaying = route.takeIf { nowPlayingOpen }
            nowPlayingOpen = false
            stacks.getValue(tab).add(route)
        }
        override fun toggleLike() = flipLike()
        override fun libraryChanged() {
            scope.launch { libraryEpoch++ }
        }
        override fun editPlaylist(header: uniffi.tonearm_android.Header) { editOpen = header }
        override fun offer(text: String, label: String, onClick: () -> Unit) {
            scope.launch {
                toastAction = ToastAction(text, label) {
                    toast = null
                    onClick()
                }
                toast = text
            }
        }
        override fun removeFromQueue(at: Int) = run {
            val title = core.removeFromQueue(at.toUInt())
            if (title.isNotEmpty()) offer("Removed $title from the queue", "Undo") { run { core.undoRemoveFromQueue() } }
            null
        }
        override fun choosePinFolder(item: Item) { menuItem = MenuRequest(item, placing = true) }
    }

    val stack = stacks.getValue(tab)
    // The account's picture, opening the sidebar, at the top of Home,
    // Explore and Library alike.
    val headerButtons: @Composable RowScope.() -> Unit = { HeaderButtons(core) }
    // Where Back goes from a tab's top: the tab before it, or Home.
    fun tabBefore() = tabsBefore.lastOrNull()?.takeIf { it != tab } ?: Tab.Home
    fun placeIn(t: Tab, at: Int = stacks.getValue(t).lastIndex) = Place(t, at, stacks.getValue(t).getOrNull(at))
    // Back closes the last of these that is open, each following a swipe
    // while it is held. The sheets' own come before them all.
    val pagesBack = rememberBackSwipe()
    BackSwipeHandler(pagesBack, stack.isNotEmpty() || tab != Tab.Home) {
        if (stack.isNotEmpty()) {
            stack.removeAt(stack.lastIndex)
        } else {
            val to = tabBefore()
            tabsBefore.removeLastOrNull()
            tab = to
        }
    }
    val playingBack = rememberBackSwipe()
    BackSwipeHandler(playingBack, nowPlayingOpen) { nowPlayingOpen = false }
    val artistMixBack = rememberBackSwipe()
    BackSwipeHandler(artistMixBack, artistMixOpen) { artistMixOpen = false }
    val sidebarBack = rememberBackSwipe()
    BackSwipeHandler(sidebarBack, Sidebar.panel.open) { Sidebar.panel.open = false }

    CompositionLocalProvider(LocalDownloads provides downloads, LocalOverscrollFactory provides rememberRubberOverscroll()) {
    Box(Modifier.fillMaxSize().background(Tonearm.bg)) {
        // The pages run to the foot of the screen, behind the mini-player and
        // the tabs; each page's list makes room for both at its end
        // (`LocalUnderPlayer`).
        val tabs = tabBarHeight()
        Box(Modifier.fillMaxSize().pushedBy(Sidebar.panel, sidebarBack)) {
            var playerHeight by remember { mutableIntStateOf(0) }
            val playerPad = with(LocalDensity.current) { playerHeight.toDp() }
            Box(Modifier.fillMaxSize()) {
                CompositionLocalProvider(LocalUnderPlayer provides playerPad + tabs) {
                // A page closed is forgotten, so opening it again starts fresh.
                val live = Tab.entries.flatMap { t -> listOf(rootKey(t)) + stacks.getValue(t).mapIndexed { i, r -> pageKey(t, i, r) } }.toSet()
                SideEffect {
                    (keptKeys - live).forEach { kept.removeState(it) }
                    keptKeys.clear()
                    keptKeys.addAll(live)
                }
                BackPages(
                    placeIn(tab),
                    before = if (stack.isNotEmpty()) placeIn(tab, stack.lastIndex - 1) else if (tab != Tab.Home) placeIn(tabBefore()) else null,
                    pagesBack,
                    id = Place::key,
                    open = live,
                    // The tabs and pages of music: the rest are light, and read
                    // what they show as they open.
                    keeps = { it.route == null || it.route.id !in OWN_ROUTES && !SettingsPages.isSettings(it.route.id) },
                ) { place ->
                val top = place.route
                val stack = stacks.getValue(place.tab)
                kept.SaveableStateProvider(place.key) {
                if (top != null && SettingsPages.isSettings(top.id)) {
                    SettingsScreen(
                        top.id, core,
                        onOpen = { stack.add(Route(it, null, "")) },
                        onBack = { if (stack.isNotEmpty()) stack.removeAt(stack.lastIndex) },
                        onToast = { toast = it },
                    )
                } else if (top?.id == FRIENDS_ROUTE) {
                    FriendsScreen(
                        core, actions, partyUi,
                        onOpenSettings = { stack.add(Route(it, null, "")) },
                        onBack = { stack.removeAt(stack.lastIndex) },
                        onToast = { toast = it },
                    )
                } else if (top?.id == PROFILE_ROUTE) {
                    ProfileScreen(
                        core, actions,
                        onOpenSettings = { stack.add(Route(it, null, "")) },
                        onOpenListening = { stack.add(Route(LISTENING_ROUTE, null, "Listening stats")) },
                        onBack = { stack.removeAt(stack.lastIndex) },
                    )
                } else if (top?.id == LISTENING_ROUTE) {
                    ListeningScreen(core, actions) { stack.removeAt(stack.lastIndex) }
                } else if (top?.id == DOWNLOADS_ROUTE) {
                    DownloadsScreen(core, actions, onOpenSettings = { stack.add(Route(it, null, "")) }) { stack.removeAt(stack.lastIndex) }
                } else if (top != null) {
                    // Pages run up under the status bar, so an artist's
                    // banner reaches the top edge.
                    PageScreen(
                        top, core, actions, libraryEpoch,
                        onMissing = { message ->
                            stack.remove(top)
                            if (top === overPlaying) nowPlayingOpen = true
                            toast = message
                        },
                    ) { stack.removeAt(stack.lastIndex) }
                } else {
                    when (place.tab) {
                        // Home runs up under the status bar, so its glows
                        // reach the top edge rather than stopping short.
                        Tab.Home -> Box {
                            HomeOpens { HomeScreen(core, actions, headerButtons) }
                        }
                        Tab.Explore -> ExploreScreen(core, actions, headerButtons)
                        Tab.Search -> SearchScreen(core, actions) { searchedWords = it }
                        Tab.Library -> LibraryScreen(
                            core, actions, libraryEpoch,
                            buttons = headerButtons,
                            onNew = { newOpen = true },
                            onSpotifySignIn = { stack.add(Route(SettingsPages.spotifySignIn, null, "")) },
                            onSignIn = { Prefs.accountNote = ""; stack.add(Route(SettingsPages.signIn, null, "")) },
                            onOpenSettings = { stack.add(Route(it, null, "")) },
                        )
                    }
                }
                }
                }
                }
            }
            Column(Modifier.align(Alignment.BottomCenter).footFade(tabs)) {
                if (now != null && controller != null) {
                    Box(Modifier.onSizeChanged { playerHeight = it.height }) {
                        MiniPlayer(
                            now, controller, cast, connect,
                            onDevices = { castOpen = true },
                            Modifier.padding(horizontal = 8.dp, vertical = 6.dp),
                            saved = liked == true || listed,
                            onSave = { SaveTo.open = core.nowPlaying()?.takeIf { it.videoId == now.id }?.asItem() },
                        ) { nowPlayingOpen = true }
                    }
                } else if (playerHeight != 0) {
                    SideEffect { playerHeight = 0 }
                }
                TabBar(tab) { picked ->
                    // The tab already open goes back to its top.
                    if (picked == tab) stacks.getValue(picked).clear() else goTab(picked)
                }
            }
        }
        // The app drops its media controller in the background and builds
        // a new one on coming back: an open Now Playing then reappears
        // where it was, not sliding up as if just opened.
        val ready = now != null && controller != null
        var rebuilt by remember { mutableStateOf(false) }
        SideEffect { if (!ready && nowPlayingOpen) rebuilt = true }
        LaunchedEffect(nowPlayingOpen) { if (!nowPlayingOpen) rebuilt = false }
        AnimatedVisibility(
            visible = nowPlayingOpen && ready,
            enter = if (rebuilt) EnterTransition.None else slideInVertically { it },
            // Swiped away, it has slid off already: gone at once, so a tap
            // on the mini-player straight after opens a fresh one.
            exit = if (swipedAway) ExitTransition.None else slideOutVertically { it },
        ) {
            if (now != null && controller != null) {
                NowPlayingScreen(
                    now, controller, core,
                    panel = panel,
                    onPanel = { panel = it },
                    onMenu = { menuItem = MenuRequest(it, nowPlaying = true) },
                    cast = cast,
                    connect = connect,
                    onCast = { castOpen = true },
                    sleeping = (sleep?.choice ?: 0u) != 0u,
                    onSleep = { sleepOpen = true },
                    onQueue = { queueOpen = true },
                    canSave = liked != null,
                    saved = liked == true || listed,
                    onSave = { SaveTo.open = core.nowPlaying()?.takeIf { it.videoId == now.id }?.asItem() },
                    onOpenArtist = { id, name -> host.open(id, name) },
                    onFollow = actions::follow,
                    onSwipedAway = { swipedAway = true },
                    back = playingBack,
                    open = nowPlayingOpen,
                    arriving = { transition.currentState != EnterExitState.Visible },
                    rateMix = rateMix != null,
                    onRated = { rateMix = null },
                    // Rises from the bottom, where its button is, and goes with
                    // a swipe down, the X or the player strip. Left open as the
                    // controller is rebuilt, it starts out open again.
                    queue = { edge ->
                        Sheet(queueOpen, { queueOpen = false }, dim = false, edge = edge) {
                            QueueSheet(core, partyUi, now, controller, ::askParty, onMenu = { song, at -> menuItem = MenuRequest(song.asItem(), queueIndex = at) }, onRemove = host::removeFromQueue) {
                                queueOpen = false
                            }
                        }
                    },
                ) { nowPlayingOpen = false }
            }
        }
        // A song's menu over everything, Now Playing too: the screen dims
        // and the menu rises from the bottom. Tap outside to close it.
        // The last song shown stays while the menu slides away.
        var shown by remember { mutableStateOf<MenuRequest?>(null) }
        if (menuItem != null) shown = menuItem
        Sheet(menuItem != null, { menuItem = null }) {
            shown?.let { ItemMenu(it, core, host) { menuItem = null } }
        }
        // Library's New sheet, the same way.
        Sheet(newOpen, { newOpen = false }) {
            NewSheet(
                signedIn = remember { core.signedIn() },
                onMix = {
                    newOpen = false
                    artistMixOpen = true
                },
            ) { collaborative ->
                newOpen = false
                namingCollab = collaborative
                namingPlaylist = true
            }
        }
        if (namingPlaylist) {
            NewPlaylistDialog(namingCollab, onDismiss = { namingPlaylist = false; saveIntoNew = null }) { name, privacy, collaborate ->
                namingPlaylist = false
                val song = saveIntoNew
                saveIntoNew = null
                scope.launch {
                    try {
                        val id = withContext(Dispatchers.IO) {
                            if (collaborate) core.createCollaborative(name, privacy) else core.createPlaylist(name, privacy)
                        }
                        libraryEpoch++
                        // From Add to playlist: the song goes in, and the page stays put.
                        if (song != null) {
                            withContext(Dispatchers.IO) { PlaylistAdds.added(id, song, core.addToPlaylist(id, song)) }
                            toast = "Added to $name"
                            return@launch
                        }
                        toast = "Made $name"
                        stacks.getValue(Tab.Library).add(Route("VL$id", null, name))
                    } catch (e: Exception) {
                        toast = e.message ?: "Couldn't make the playlist"
                    }
                }
            }
        }
        // New > Mix: "Pick music", over everything, as the phone app's.
        AnimatedVisibility(
            artistMixOpen,
            enter = slideInVertically(tween(300, easing = CubicBezierEasing(0.22f, 1f, 0.36f, 1f))) { it },
            exit = slideOutVertically(tween(220, easing = FastOutSlowInEasing)) { it },
        ) {
            Box(Modifier.sinksWith(artistMixBack)) {
                ArtistMixScreen(core, onClose = { artistMixOpen = false }, onToast = { toast = it }) { id, title ->
                    artistMixOpen = false
                    actions.playItem(playlistItem(id, title))
                }
            }
        }
        // Edit playlist, the same way as New.
        var editShown by remember { mutableStateOf<uniffi.tonearm_android.Header?>(null) }
        if (editOpen != null) editShown = editOpen
        Sheet(editOpen != null, { editOpen = null }) {
            editShown?.let { header ->
                EditPlaylistSheet(
                    header,
                    onCollaborate = {
                        editOpen = null
                        header.playlistId?.let { collabOpen = CollabRequest(it, header.title) }
                    },
                    onCancel = { editOpen = null },
                    onDelete = {
                        editOpen = null
                        val id = header.playlistId ?: return@EditPlaylistSheet
                        scope.launch {
                            try {
                                withContext(Dispatchers.IO) { core.deletePlaylist(id) }
                                toast = "Deleted ${header.title}"
                                PageCache.forgetPlaylist(id)
                                libraryEpoch++
                                // The page of a deleted playlist has nothing
                                // left to show: back to where it was opened.
                                val pages = stacks.getValue(tab)
                                if (pages.lastOrNull()?.id?.removePrefix("VL") == id.removePrefix("VL")) {
                                    pages.removeAt(pages.lastIndex)
                                }
                            } catch (e: Exception) {
                                toast = e.message ?: "Couldn't delete the playlist"
                            }
                        }
                    },
                ) { edit ->
                    editOpen = null
                    if (edit.newTitle == null && edit.description == null && edit.privacy == null && edit.vote == null) {
                        return@EditPlaylistSheet
                    }
                    scope.launch {
                        try {
                            withContext(Dispatchers.IO) {
                                core.editPlaylistDetails(edit.playlistId, edit.newTitle, edit.description, edit.privacy)
                                edit.vote?.let { core.setVotePermission(edit.playlistId, it) }
                            }
                            toast = "Saved ${edit.title}"
                        } catch (e: Exception) {
                            toast = e.message ?: "Couldn't save the playlist"
                        }
                        // The page and the library show it as it now is.
                        PageCache.forgetPlaylist(edit.playlistId)
                        CollabChanges.count++
                        libraryEpoch++
                    }
                }
            }
        }
        // A collaborative playlist's Collaborate sheet, the same way as New.
        // The last one shown stays while the sheet slides away.
        var collabShown by remember { mutableStateOf<CollabRequest?>(null) }
        if (collabOpen != null) collabShown = collabOpen
        Sheet(collabOpen != null, { collabOpen = null }) {
            collabShown?.let { request ->
                CollabSheet(
                    request, core,
                    onToast = { toast = it },
                    onOpen = { id, name ->
                        collabOpen = null
                        nowPlayingOpen = false
                        stacks.getValue(tab).add(Route(id, null, name))
                    },
                    onChanged = { libraryEpoch++ },
                )
            }
        }
        invite?.let { (asked, opened) ->
            InviteDialog(
                asked, inviteBusy,
                onDecline = { invite = null },
                onJoin = {
                    inviteBusy = true
                    scope.launch {
                        try {
                            withContext(Dispatchers.IO) { core.inviteJoin() }
                            invite = null
                            libraryEpoch++
                            nowPlayingOpen = false
                            goTab(Tab.Library)
                            stacks.getValue(Tab.Library).add(Route(opened.browseId, opened.params, ""))
                        } catch (e: Exception) {
                            toast = e.message ?: "Couldn't join"
                        }
                        inviteBusy = false
                    }
                },
            )
        }
        // The profile sidebar, from the right edge over everything, the
        // page pushed aside under it (`pushedBy` above).
        SidePanel(Sidebar.panel, sidebarBack) {
            val go = { route: Route ->
                Sidebar.panel.open = false
                nowPlayingOpen = false
                stacks.getValue(tab).add(route)
            }
            SidebarContent(
                core,
                onProfile = { go(Route(PROFILE_ROUTE, null, "Profile")) },
                onFriends = { go(Route(FRIENDS_ROUTE, null, "Friends")) },
                onSettings = { go(Route(SettingsPages.root, null, "Settings")) },
                onToast = { toast = it },
            )
        }
        // Add to playlist, from the player bar's plus.
        var saveShown by remember { mutableStateOf<Item?>(null) }
        SaveTo.open?.let { saveShown = it }
        Sheet(SaveTo.open != null, { SaveTo.open = null }) {
            saveShown?.let { item ->
                SaveToSheet(
                    item, core,
                    onNew = new@{
                        // Said before the name is typed, not after.
                        if (!core.signedIn()) {
                            toast = "Sign in to YouTube Music in Settings to make a playlist"
                            return@new
                        }
                        SaveTo.open = null
                        saveIntoNew = item
                        namingCollab = false
                        namingPlaylist = true
                    },
                    onToast = { toast = it },
                ) { SaveTo.open = null }
            }
        }
        // Swap song, for one of yours in a Party.
        fun swapSong(old: Item, new: Item) {
            SwapSong.open = null
            scope.launch {
                val swapped = withContext(Dispatchers.IO) { core.partySwap(old, new) }
                if (swapped.done) toastAction = ToastAction(swapped.told, "Undo") { swapSong(new, old) }
                toast = swapped.told
            }
        }
        var swapShown by remember { mutableStateOf<uniffi.tonearm_android.PartySwapOffer?>(null) }
        SwapSong.open?.let { swapShown = it }
        Sheet(SwapSong.open != null, { SwapSong.open = null }) {
            swapShown?.let { offer ->
                SwapSongSheet(offer, core, onToast = { toast = it }, onPick = { if (SwapSong.open != null) swapSong(offer.old, it) }) { SwapSong.open = null }
            }
        }
        var lyricsShown by remember { mutableStateOf<LyricsToShare?>(null) }
        LyricsShare.open?.let { lyricsShown = it }
        Sheet(LyricsShare.open != null, { LyricsShare.open = null }) {
            lyricsShown?.let { song -> LyricsShareSheet(song, onToast = { toast = it }) { LyricsShare.open = null } }
        }
        // The lyrics stay in sight as their singing is turned down.
        Sheet(Singing.open, { Singing.open = false }, dim = false) { controller?.let { SingingSheet(it) } }
        // Sound sync for the output playing, from Now Playing's menu.
        Sheet(SoundSync.open, { SoundSync.open = false }) { SoundSyncSheet() }
        // The sleep timer's sheet, the same way.
        Sheet(sleepOpen, { sleepOpen = false }) {
                SleepSheet(sleep) { line ->
                    sleepOpen = false
                    if (line.asks) {
                        sleepLengthOpen = true
                    } else scope.launch {
                        withContext(Dispatchers.IO) {
                            core.setSleep(line.choice)
                            runCatching { core.sleepTimer() }.getOrNull()?.let { sleep = it }
                        }
                    }
                }
        }
        Sheet(sleepLengthOpen, { sleepLengthOpen = false }) {
            SleepLengthSheet({ sleepLengthOpen = false }) { minutes ->
                sleepLengthOpen = false
                scope.launch {
                    sleep = withContext(Dispatchers.IO) {
                        core.setSleepLength(minutes.toUInt())
                        core.sleepTimer()
                    }
                }
            }
        }
        // Report last mix, from the playing song's menu. What was opened
        // stays drawn while the sheet slides away.
        val reporting = MixReport.open
        var reportShown by remember { mutableStateOf<uniffi.tonearm_android.LastMix?>(null) }
        var reportBusy by remember { mutableStateOf(false) }
        val reportReasons = remember { core.mixReportReasons() }
        if (reporting != null) reportShown = reporting
        Sheet(reporting != null, { MixReport.open = null }) {
            reportShown?.let { mix ->
                MixReportSheet(mix, reportReasons, reportBusy, { MixReport.open = null }) { reasons, note ->
                    reportBusy = true
                    scope.launch {
                        val sent = runCatching { withContext(Dispatchers.IO) { core.sendMixReport(reasons, note) } }
                        reportBusy = false
                        sent.onSuccess { MixReport.open = null; toast = "Thanks, sent" }
                            .onFailure { toast = "Couldn't send the report: ${it.message}" }
                    }
                }
            }
        }
        var peopleShown by remember { mutableStateOf<Item?>(null) }
        SongPeople.open?.let { peopleShown = it }
        Sheet(SongPeople.open != null, { SongPeople.open = null }) { peopleShown?.let { SongPeopleSheet(it) } }
        Sheet(LiveDj.open, { LiveDj.open = false }) {
            LiveDjSheet(
                core,
                onCancel = { LiveDj.open = false },
                onSignIn = {
                    LiveDj.open = false
                    toTonearmAccount()
                },
            ) { genres, level -> startDj { core.djStart(genres, level.toUInt()) } }
        }
        // Up to date for Devices and the Party's own sheets, with or without
        // the queue open under them.
        if (castOpen || partyUi.sheet || partyUi.chooser) {
            remember { partyUi.refresh(core) }
            LaunchedEffect(Unit) { partyUi.follow(core) }
        }
        LaunchedEffect(castOpen, connect?.library) {
            if (castOpen || connect?.library == true) onNetworkNeeded()
        }
        // The Devices sheet, the same way: dimmed behind, rising from the bottom.
        Sheet(castOpen, { castOpen = false }) {
                CastSheet(
                    cast,
                    connect,
                    output = rememberOutputDevice(),
                    inParty = partyUi.party != null,
                    onParty = {
                        castOpen = false
                        if (partyUi.party == null) partyUi.chooser = true else partyUi.sheet = true
                    },
                    onClose = { castOpen = false },
                    onSignIn = { castOpen = false; toTonearmAccount() },
                    onConnectPick = { index ->
                        scope.launch {
                            val told = withContext(Dispatchers.IO) { runCatching { core.connectPick(index.toUInt()) }.getOrNull() }
                            if (!told.isNullOrEmpty()) toast = told
                        }
                    },
                    onConnectOn = {
                        scope.launch {
                            withContext(Dispatchers.IO) {
                                core.setConnectOn(true)
                                runCatching { core.connectView() }.getOrNull()?.let { connect = it }
                            }
                        }
                    },
                    onPick = { index ->
                        val phone = phoneName(context)
                        scope.launch {
                            withContext(Dispatchers.IO) {
                                try {
                                    core.castPick(index, phone)
                                } catch (e: Exception) {
                                    toast = e.message ?: "Couldn't use that device"
                                }
                                runCatching { core.castState() }.getOrNull()?.let { cast = it }
                            }
                        }
                    },
                    onVolume = { level ->
                        scope.launch { withContext(Dispatchers.IO) { runCatching { core.castVolume(level) } } }
                    },
                )
        }
        AnimatedVisibility(mixEdit != null, enter = fadeIn(), exit = fadeOut()) {
            Box(
                Modifier.fillMaxSize().background(Color(0x99000000)).clickable(
                    interactionSource = remember { MutableInteractionSource() },
                    indication = null,
                ) { mixEdit = null },
            )
        }
        var shownMixEdit by remember { mutableStateOf<Pair<Item, Item>?>(null) }
        if (mixEdit != null) shownMixEdit = mixEdit
        AnimatedVisibility(
            mixEdit != null,
            modifier = Modifier.align(Alignment.BottomCenter),
            enter = fadeIn(tween(220, easing = CubicBezierEasing(0.22f, 1f, 0.36f, 1f))) +
                slideInVertically(tween(220, easing = CubicBezierEasing(0.22f, 1f, 0.36f, 1f))) { 16 },
            exit = fadeOut(tween(220, easing = CubicBezierEasing(0.22f, 1f, 0.36f, 1f))) +
                slideOutVertically(tween(220, easing = CubicBezierEasing(0.22f, 1f, 0.36f, 1f))) { 16 },
        ) {
            shownMixEdit?.let { (from, to) ->
                MixSheet(from, to, core, onClose = { mixEdit = null }) { message -> toast = message }
            }
        }
        // The Party's sheet, from the Party bar over the queue. Under the
        // choices, which it asks through.
        Sheet(partyUi.sheet, { partyUi.sheet = false }) {
            PartySheet(core, partyUi, ::askParty)
        }
        // A pick-one list asked for from a page (Library's Sort by) or the
        // transition editor (Save's menu), so drawn after it, over it. What
        // was asked stays drawn while the sheet slides away.
        val choice = Choices.open
        var choiceShown by remember { mutableStateOf<ChoiceRequest?>(null) }
        if (choice != null) choiceShown = choice
        Sheet(choice != null, { Choices.open = null }) {
            choiceShown?.let { c ->
                ChoiceSheet(c.title, "", c.options, c.picked, c.marks) { i ->
                    Choices.open = null
                    c.onPick(i)
                }
            }
        }
        if (partyUi.chooser) PartyChooser(core, partyUi)
        // Friends' popups (docs/friends.md), above the mini-player and tabs.
        FriendsPopups(core, partyUi, Modifier.align(Alignment.BottomCenter).padding(bottom = tabs + 8.dp)) { toast = it }
        // The last words stay while the toast slides away.
        var lastToast by remember { mutableStateOf("") }
        toast?.let { lastToast = it }
        // Over the keyboard while that is open.
        val keyboard = with(LocalDensity.current) { WindowInsets.ime.getBottom(this).toDp() }
        AnimatedVisibility(
            toast != null,
            modifier = Modifier.align(Alignment.BottomCenter).padding(bottom = maxOf(150.dp, keyboard + 16.dp)),
            enter = slideInVertically(
                androidx.compose.animation.core.spring(dampingRatio = 0.7f, stiffness = 500f),
            ) { it / 2 } + fadeIn(tween(160)),
            exit = slideOutVertically(tween(160)) { it / 3 } + fadeOut(tween(160)),
        ) {
            Toast(lastToast, toastAction?.takeIf { it.text == lastToast })
        }
        // Asked before joining a Party, however the code came; Not now joins nothing.
        partyUi.asking?.let { look ->
            PartyJoinSheet(
                look,
                busy = partyUi.busy,
                onJoin = { here, onError -> partyUi.join(core, context, look, here, onError) },
                onCancel = { partyUi.asking = null },
            )
        }
        YouTubeAsk.question?.let { asked ->
            ConfirmDialog(
                title = asked.title,
                text = asked.about,
                cancel = "Use this one here",
                confirm = "Switch to that one",
                onDismiss = { YouTubeAsk.answered(core) },
            ) {
                YouTubeAsk.answered(core)
                nowPlayingOpen = false
                stacks.getValue(tab).add(Route(SettingsPages.signIn, null, "Sign in"))
            }
        }
        if (needsSignIn) {
            SignInDialog(onDismiss = { needsSignIn = false; answeredFor = failed }) {
                needsSignIn = false
                answeredFor = failed
                nowPlayingOpen = false
                stacks.getValue(tab).add(Route(SettingsPages.signIn, null, "Sign in"))
            }
        }
    }
    }
}

/** A tab's heading, the same on Home, Explore and Library: the title in a
 *  row as tall as Home's buttons beside it, so it sits at the same height
 *  on every tab, buttons or not. `trailing` goes at the right. */
@Composable
fun TabHeading(title: String, trailing: (@Composable RowScope.() -> Unit)? = null) {
    Row(
        Modifier.fillMaxWidth()
            .padding(start = 16.dp, end = if (trailing != null) 4.dp else 16.dp)
            .padding(top = 14.dp, bottom = 10.dp)
            .heightIn(min = 44.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        // Smaller where a button beside it, or a large text size, leaves less room.
        val laid = remember { Laid() }
        BasicText(
            title,
            Modifier.weight(1f).padding(end = if (trailing != null) 8.dp else 0.dp).onEdge(laid),
            onTextLayout = { laid.text = it },
            style = TextStyle(color = Tonearm.text, fontFamily = Tonearm.font, fontWeight = FontWeight.ExtraBold),
            maxLines = 1, overflow = TextOverflow.Ellipsis,
            autoSize = TextAutoSize.StepBased(minFontSize = 14.sp, maxFontSize = 28.sp, stepSize = 1.sp),
        )
        trailing?.invoke(this)
    }
}

/** When a song couldn't play signed out: why, and a way in. Styled as the settings' choice dialogs. */
@Composable
fun SignInDialog(onDismiss: () -> Unit, onSignIn: () -> Unit) {
    ConfirmDialog(
        title = "Sign in to play songs",
        text = "YouTube needs you signed in to play songs on this network.",
        cancel = "Not now",
        confirm = "Sign in",
        onDismiss = onDismiss,
        onConfirm = onSignIn,
    )
}

/** A question with two answers. */
@Composable
fun ConfirmDialog(
    title: String,
    text: String,
    confirm: String,
    cancel: String = "Cancel",
    danger: Boolean = false,
    onDismiss: () -> Unit,
    onConfirm: () -> Unit,
) = CardDialog(
    onDismiss, title, about = text,
    buttons = {
        PillButton(cancel, onClick = onDismiss)
        PillButton(confirm, primary = true, danger = danger, onClick = onConfirm)
    },
)

/** What every dialog is drawn on: a card over the dimmed page with its
 *  [title], what it is [about], [content], which scrolls when the screen is
 *  too short for it, and its [buttons] at the right under that. */
@Composable
fun CardDialog(
    onDismiss: () -> Unit,
    title: String = "",
    about: String = "",
    /** Nearly as wide as the screen, for one with much to show. */
    wide: Boolean = false,
    /** Room at the content's sides: 0 for rows that reach the card's own. */
    side: Dp = CARD_EDGE,
    centred: Boolean = false,
    buttons: (@Composable RowScope.() -> Unit)? = null,
    content: (@Composable ColumnScope.() -> Unit)? = null,
) {
    // shared-overlay
    androidx.compose.ui.window.Dialog(onDismiss, androidx.compose.ui.window.DialogProperties(usePlatformDefaultWidth = !wide)) {
        Column(
            Modifier.then(if (wide) Modifier.padding(horizontal = 12.dp, vertical = 24.dp) else Modifier)
                .fillMaxWidth().clip(Tonearm.panelShape).background(Tonearm.raised)
                .border(1.dp, Tonearm.line, Tonearm.panelShape)
                .padding(vertical = CARD_EDGE),
        ) {
            if (title.isNotEmpty()) Title(title, size = 20.sp, weight = FontWeight.Bold, lines = 3, modifier = Modifier.padding(horizontal = CARD_EDGE))
            if (about.isNotEmpty()) {
                Dim(about, 15.sp, lines = 12, modifier = Modifier.padding(start = CARD_EDGE, end = CARD_EDGE, top = 8.dp))
            }
            if (content != null) {
                if (title.isNotEmpty()) Spacer(Modifier.height(16.dp))
                FadingScroll(Modifier.weight(1f, fill = false).fillMaxWidth()) {
                    Column(
                        Modifier.fillMaxWidth().padding(horizontal = side),
                        horizontalAlignment = if (centred) Alignment.CenterHorizontally else Alignment.Start,
                        content = content,
                    )
                }
            }
            if (buttons != null) {
                Row(
                    Modifier.fillMaxWidth().padding(start = CARD_EDGE, end = CARD_EDGE, top = 20.dp),
                    horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.End),
                    content = buttons,
                )
            }
        }
    }
}

/** Where a [CardDialog]'s words start. */
val CARD_EDGE = 20.dp

/**
 * Behind the status bar, on every page that scrolls under it, as YouTube
 * Music's: at the top the page runs up behind the clock, under a light
 * fade so it reads over a bright banner or Home's glows. Scrolled, the bar
 * turns solid, the page's background, so what scrolls up goes under it
 * instead of showing behind the clock.
 */
@Composable
fun StatusBar(scrolled: Boolean) {
    val solid by animateFloatAsState(if (scrolled) 1f else 0f, tween(150), label = "status bar")
    Box(Modifier.fillMaxWidth()) {
        Box(
            Modifier.fillMaxWidth().windowInsetsTopHeight(WindowInsets.statusBars.add(WindowInsets(top = 24.dp)))
                .graphicsLayer { alpha = 1f - solid }
                .background(
                    androidx.compose.ui.graphics.Brush.verticalGradient(
                        0f to androidx.compose.ui.graphics.Color(0x8C000000),
                        1f to androidx.compose.ui.graphics.Color.Transparent,
                    ),
                ),
        )
        Box(
            Modifier.fillMaxWidth().windowInsetsTopHeight(WindowInsets.statusBars)
                .graphicsLayer { alpha = solid }
                .background(Tonearm.bg),
        )
    }
}

private val TAB_ROW = 62.dp

/** How tall the tabs are, with the system's own bar under them. */
@Composable
private fun tabBarHeight(): Dp = TAB_ROW + WindowInsets.navigationBars.asPaddingValues().calculateBottomPadding()

/** The page going dark under the mini-player and the tabs, from a little
 *  above them: most of it gone by the [tabs]' words, so they read
 *  over any cover, and all of it at the foot of the screen. */
private fun Modifier.footFade(tabs: Dp): Modifier = drawBehind {
    val lead = 32.dp.toPx()
    val whole = size.height + lead
    val atTabs = 1f - tabs.toPx() / whole
    drawRect(
        androidx.compose.ui.graphics.Brush.verticalGradient(
            0f to Tonearm.bg.copy(alpha = 0f),
            atTabs / 2 to Tonearm.bg.copy(alpha = 0.3f),
            atTabs to Tonearm.bg.copy(alpha = 0.7f),
            (1f + atTabs) / 2 to Tonearm.bg.copy(alpha = 0.9f),
            1f to Tonearm.bg,
            startY = -lead, endY = size.height,
        ),
        topLeft = androidx.compose.ui.geometry.Offset(0f, -lead),
        size = androidx.compose.ui.geometry.Size(size.width, whole),
    )
}

@Composable
fun TabBar(tab: Tab, onPick: (Tab) -> Unit) {
    // The page under it takes no touch, beside the system's bar either.
    Box(Modifier.fillMaxWidth().clickable(interactionSource = null, indication = null) {}) {
        Row(Modifier.fillMaxWidth().navigationBarsPadding().height(TAB_ROW)) {
            Tab.entries.forEach { t ->
                val on = t == tab
                Column(
                    Modifier.weight(1f).fillMaxHeight().clickable { onPick(t) },
                    horizontalAlignment = Alignment.CenterHorizontally,
                    verticalArrangement = Arrangement.Center,
                ) {
                    // The page open shows the icon filled, as the desktop's menu.
                    Icon(t.glyph, role = IconRole.Nav, filled = on && t != Tab.Search, tone = if (on) IconTone.Strong else IconTone.Idle)
                    Spacer(Modifier.height(3.dp))
                    Text(t.label, color = if (on) Tonearm.text else Tonearm.dim, fontFamily = Tonearm.font,
                        fontWeight = if (on) FontWeight.SemiBold else FontWeight.Medium, fontSize = 11.sp)
                }
            }
        }
    }
}

/** The icon a toast's words call for, and its colour: as the desktop's,
 *  where each place says which. Here the words tell. */
private fun toastIcon(text: String): Pair<String, IconTone>? {
    val t = text.lowercase()
    return when {
        t.startsWith("couldn't") || t.startsWith("could not") || t.startsWith("you're offline") ||
            t.contains("didn't work") || t.contains("failed") -> Icons.warningCircle to IconTone.Bad
        t.startsWith("liked") || t.contains("liked songs") -> Icons.heart to IconTone.Good
        t.contains("plays next") -> Icons.playNext to IconTone.Dark
        t.contains("to the queue") || t.contains("to queue") -> Icons.addQueue to IconTone.Dark
        t.startsWith("download") -> Icons.download to IconTone.Dark
        t.startsWith("removed") || t.startsWith("deleted") -> Icons.trash to IconTone.Dark
        t.contains("copied") -> Icons.link to IconTone.Dark
        t.startsWith("mix mode") -> Icons.mix to IconTone.Mix
        t.startsWith("undid") -> Icons.undo to IconTone.Dark
        t.startsWith("added") || t.startsWith("saved") || t.startsWith("made") ||
            t.startsWith("invited") || t.contains("request sent") || t.contains("cleared") ->
            Icons.checkCircle to IconTone.Good
        else -> null
    }
}

/** A button on the toast saying [text], such as Undo. */
class ToastAction(val text: String, val label: String, val onClick: () -> Unit)

/** A light card over the player, as Spotify's and the desktop's: an icon
 *  for what happened, then the words, and a button where there is something
 *  to do about it. */
@Composable
fun Toast(text: String, action: ToastAction? = null, modifier: Modifier = Modifier) {
    val icon = toastIcon(text)
    Row(
        modifier.padding(horizontal = 24.dp)
            .shadow(16.dp, Tonearm.iconShape)
            .clip(Tonearm.iconShape)
            .background(Color(0xFFF2F2F5))
            .heightIn(min = 48.dp)
            .padding(start = if (icon != null) 14.dp else 18.dp, end = if (action != null) 6.dp else 18.dp)
            .padding(vertical = if (action != null) 6.dp else 12.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        if (icon != null) {
            Icon(icon.first, role = IconRole.Control, filled = icon.first == Icons.heart, tone = icon.second)
            Spacer(Modifier.width(10.dp))
        }
        Title(text, size = 14.sp, weight = FontWeight.SemiBold, lines = 3, color = Color(0xFF08080A), modifier = Modifier.weight(1f, fill = false))
        if (action != null) {
            Spacer(Modifier.width(6.dp))
            Box(Modifier.clip(Tonearm.iconShape).clickable(onClick = action.onClick).padding(horizontal = 12.dp, vertical = 9.dp)) {
                Title(action.label, size = 14.sp, weight = FontWeight.Bold, color = Color(0xFF08080A))
            }
        }
    }
}

// ------------------------------------------------------------------- tabs

@Composable
fun HomeScreen(core: Core, actions: Actions, buttons: @Composable RowScope.() -> Unit) {
    // Back on Home: Quick access is read again, with what you played since
    // (not as it scrolls out of sight and back, which reshuffled it).
    LaunchedEffect(LocalPageVisit.current) { QuickAccess.changed() }
    // A mood chip shows Home again, picked for that mood. Kept while a page
    // opened from it is on top, so Back finds the same chip picked.
    var chip by rememberSaveable { mutableStateOf<Pair<String, String?>?>(null) }
    // The chips last shown: they stay up while a chip's page loads, with
    // only the shelves under them loading.
    var homeFailed by remember { mutableStateOf(false) }
    var lastChips by remember { mutableStateOf<List<uniffi.tonearm_android.Chip>>(emptyList()) }
    // How far along the chips are scrolled, kept here: the row is drawn
    // again in a new place as a chip's page loads and once it has, which
    // sent it back to the start.
    val chipsScroll = rememberLazyListState()
    // One scroll for Home and its moods, so a chip picked stays under the
    // finger while the page under it changes.
    val list = rememberPageScroll(chip ?: "home")
    HomeSkyClock(core)
    // Tonearm Mixes making today's mixes: Home shows its card, and once they
    // are made its row alone is fetched and fades in where the card was.
    var djWaiting by remember { mutableStateOf(false) }
    LaunchedEffect(djWaiting) {
        while (djWaiting) {
            kotlinx.coroutines.delay(2000)
            val fresh = withContext(Dispatchers.IO) {
                runCatching {
                    if (uniffi.tonearm_android.djMaking() == null && !uniffi.tonearm_android.djIsNewDay()) {
                        Result.success(core.djShelf())
                    } else null
                }.getOrNull()
            }
            if (fresh != null) {
                // The card finishes and stays up a few seconds, then shrinks
                // to its strip as today's fade in. (Waiting stops last: it
                // ends this loop.)
                djCardFinish()
                // The card shrinks itself once "All done" has been read; off
                // screen, it can't, so after a while it's done here.
                djCardAwaitShrunk(20_000)
                djCardShrink()
                DjFresh.shelf = fresh.getOrNull()
                DjFresh.done = true
                djWaiting = false
            }
        }
    }
    // Another of the account's devices began making them: Home loads again
    // to show the card, once a making.
    val inSight = LocalPageInSight.current
    LaunchedEffect(chip, inSight) {
        if (!inSight) return@LaunchedEffect
        var shown = false
        while (chip == null) {
            kotlinx.coroutines.delay(3000)
            val making = withContext(Dispatchers.IO) { runCatching { uniffi.tonearm_android.djMaking() }.getOrNull() }
            if (making == null) {
                shown = false
            } else if (!djWaiting && !shown) {
                shown = true
                djCardReset()
                DjFresh.round++
            }
        }
    }
    PageView(
        topWhileLoading = true,
        key = chip ?: "home",
        round = if (chip == null) DjFresh.round else 0,
        standIn = if (chip == null) core::blankHome else null,
        above = if (chip == null) QuickAccess.above else emptySet(),
        underStatusBar = true,
        load = { soFar ->
            homeFailed = false
            withContext(Dispatchers.IO) {
                chip?.let { (id, params) -> core.browse(id, params) } ?: runCatching {
                    core.homePage(object : uniffi.tonearm_android.HomeSoFar {
                        override fun page(page: uniffi.tonearm_android.Page) = soFar(page)
                    })
                }.onFailure { homeFailed = true }.getOrThrow().also { page ->
                    // Home brought new picks for Quick access: read it again.
                    if (core.takeQuickAccessChange()) QuickAccess.changed()
                    djWaiting = page.shelves.any { s -> s.items.any { it.browseId == DJ_MAKING && it.subtitle == DJ_MAKING_NOW } }
                    if (djWaiting) {
                        djCardReset()
                        DjFresh.done = false
                        DjFresh.shelf = null
                    }
                }
            }
        },
        more = { token -> withContext(Dispatchers.IO) { core.more(token) } },
        actions = actions,
        listState = list,
        pinned = { TabHeading("Home", trailing = buttons) },
        panel = { scrolled -> HomeSkyView(scrolled) },
        // The greeting, Quick access and the moods, there from the start
        // and on every mood's page.
        top = { page ->
            Stayed(true) {
                Column {
                    PinnedSpace()
                    HomeHello()
                    Stayed(QuickAccess.shownAt != null) { QuickAccessShelf(core, actions) }
                    Spacer(Modifier.height(14.dp))
                    val coming = page == null || page.shelves.any { it.blank }
                    val chips = page?.chips?.takeIf { it.isNotEmpty() || !coming } ?: lastChips
                    if (coming && chips.isEmpty() && !homeFailed) BlankChips()
                    Stayed(lastChips.isNotEmpty()) {
                        if (chips.isNotEmpty()) {
                            LazyRow(
                                state = chipsScroll,
                                contentPadding = PaddingValues(horizontal = 16.dp),
                                horizontalArrangement = Arrangement.spacedBy(8.dp),
                            ) {
                                items(chips) { c ->
                                    // While a page loads, the chip just tapped is the
                                    // one lit (or none, going back to Home).
                                    val on = if (page != null) c.selected else chip == (c.browseId to c.params)
                                    Chip(c.title, selected = on) {
                                        chip = if (on) null else c.browseId to c.params
                                    }
                                }
                            }
                        }
                    }
                    if (page != null && page.chips.isNotEmpty()) SideEffect { lastChips = page.chips }
                }
            }
        },
    )
}

@Composable
fun ExploreScreen(core: Core, actions: Actions, buttons: @Composable RowScope.() -> Unit) {
    PageView(
        key = "explore",
        underStatusBar = true,
        blank = Blank.EXPLORE,
        load = { withContext(Dispatchers.IO) { core.explore() } },
        more = { token -> withContext(Dispatchers.IO) { core.more(token) } },
        actions = actions,
        topWhileLoading = true,
        // The title stays put as the page scrolls, as Home's.
        pinned = { TabHeading("Explore", trailing = buttons) },
        top = { PinnedSpace() },
    )
}

@Composable
fun SearchScreen(core: Core, actions: Actions, onSearched: (String?) -> Unit = {}) {
    val focus = LocalFocusManager.current
    val keyboard = LocalSoftwareKeyboardController.current
    // Whether the suggestions are up: from the box taking the cursor or
    // typing, until a search, a tap on something, or Back. The keyboard
    // going away leaves them up.
    var suggesting by remember { mutableStateOf(false) }
    // Clearing focus alone can leave the keyboard up.
    fun putAway() {
        suggesting = false
        focus.clearFocus()
        // Last: Android 8 gives the box the cursor back, and the keyboard.
        keyboard?.hide()
    }
    var query by rememberSaveable { mutableStateOf("") }
    var searched by rememberSaveable { mutableStateOf<String?>(null) }
    // Which tab of the results: 0 all, then songs, albums, artists,
    // playlists, podcasts. A new search starts on All.
    var searchTab by rememberSaveable { mutableIntStateOf(0) }
    // The results showing, for Now playing's "Playing from" line.
    // While the suggestions are up, a song tapped there comes from what is
    // typed.
    LaunchedEffect(searched, query, suggesting) {
        onSearched(
            when {
                query.isBlank() -> null
                suggesting -> query.trim()
                else -> searched
            },
        )
    }
    // Anything tapped in the results puts the keyboard away first.
    val away = actions.puttingAway(::putAway)
    val tapped = object : Actions by away {
        // A song in search results plays with the queue YouTube Music makes
        // for it, its radio, not the rest of the results.
        override fun playList(items: List<Item>, index: Int, all: Boolean) = away.playRadio(items[index])
    }
    val scope = rememberCoroutineScope()
    var focused by remember { mutableStateOf(false) }
    var recent by remember { mutableStateOf(emptyList<String>()) }
    LaunchedEffect(LocalPageVisit.current) { recent = withContext(Dispatchers.IO) { core.recentSearches() } }
    // The list for what is typed: shown at once when fetched a moment ago,
    // else asked for once typing pauses. A newer letter cancels the wait.
    var found by remember { mutableStateOf<Suggestions?>(null) }
    var finding by remember { mutableStateOf(false) }
    val onFirst = { first: Suggestions -> found = first }
    LaunchedEffect(query) {
        val typed = query.trim()
        if (typed.isEmpty()) {
            found = null
            finding = false
            return@LaunchedEffect
        }
        core.cachedSuggestions(typed)?.let {
            found = it
            finding = false
            return@LaunchedEffect
        }
        found = null
        finding = true
        delay(core.suggestDelayMs().toLong())
        // A failed list isn't worth a message; Search still searches.
        val whole = withContext(Dispatchers.IO) {
            runCatching {
                core.suggestions(typed, object : uniffi.tonearm_android.SearchesFirst {
                    // The whole list may be here by the time this is shown.
                    override fun searches(found: Suggestions) { launch(Dispatchers.Main) { if (finding) onFirst(found) } }
                })
            }.getOrNull()
        }
        found = whole
        finding = false
    }
    fun search(text: String) {
        val words = text.trim()
        if (words.isEmpty()) return
        // A collaborative playlist's invite link pasted in: its invite, as
        // on the desktop, rather than a search for it.
        if (uniffi.tonearm_android.isInviteLink(words)) {
            putAway()
            query = ""
            InviteLinks.pending = words
            return
        }
        putAway()
        query = words
        searched = words
        searchTab = 0
        scope.launch {
            recent = withContext(Dispatchers.IO) {
                core.rememberSearch(words)
                core.recentSearches()
            }
        }
    }
    // The list shows from the box taking the cursor, once there is
    // something to list. Back is not one of its steps: with the keyboard up
    // the keyboard hears it first; else it leaves Search for Home, as the
    // app's own Back does (the user asked).
    LaunchedEffect(focused) { if (focused) suggesting = true }
    val listing = suggesting && (query.isNotBlank() || recent.isNotEmpty())
    // The song button: the microphone is asked for the first time, and what
    // is playing pauses while it listens, so it isn't the song it hears.
    val context = LocalContext.current
    var listening by remember { mutableStateOf(false) }
    var resumeAfter by remember { mutableStateOf(false) }
    fun startListening() {
        putAway()
        resumeAfter = actions.playingNow
        if (resumeAfter) actions.togglePlay()
        listening = true
    }
    val microphone = androidx.activity.compose.rememberLauncherForActivityResult(
        androidx.activity.result.contract.ActivityResultContracts.RequestPermission(),
    ) { granted -> 
        if (granted) startListening()
        else android.widget.Toast.makeText(context, "Tonearm needs the microphone to hear the song", android.widget.Toast.LENGTH_SHORT).show()
    }
    if (listening) {
        fun wordsOf(heard: uniffi.tonearm_android.HeardSong) =
            listOf(heard.title, heard.artist).filter { it.isNotBlank() }.joinToString(" ")
        SongListener(
            core,
            // Play: the first song YouTube Music finds for it, with its radio.
            // (The listener has looked it up already, unless that failed.)
            onPlay = { heard, found ->
                listening = false
                resumeAfter = false
                val words = wordsOf(heard)
                search(words)
                scope.launch {
                    val first = found ?: withContext(Dispatchers.IO) {
                        runCatching { core.searchTab(words, 1u) }.getOrNull()
                    }?.shelves?.flatMap { it.items }?.firstOrNull { it.videoId != null }
                    if (first != null) actions.playRadio(first)
                }
            },
            onResults = { heard ->
                listening = false
                resumeAfter = false
                search(wordsOf(heard))
            },
            onClose = {
                listening = false
                if (resumeAfter && !actions.playingNow) actions.togglePlay()
                resumeAfter = false
            },
        )
    }
    val words = searched
    val results = !listing && words != null && query.isNotBlank()
    val tab = searchTab
    val resultsKey = "search:$words:$tab"
    val resultsList = rememberPageScroll(resultsKey, resultsKey)
    val moodsList = rememberLazyListState()
    val suggestList = rememberLazyListState()
    // The box, and the tabs over results, stay put; the results fade out
    // under them, as Home's page under its title.
    PinnedHeaderPage("search", when { listing -> suggestList; results -> resultsList; else -> moodsList }, header = {
        SearchBox(
            query,
            { query = it; suggesting = true },
            { focused = it },
            onListen = {
                val granted = androidx.core.content.ContextCompat.checkSelfPermission(
                    context, android.Manifest.permission.RECORD_AUDIO,
                ) == android.content.pm.PackageManager.PERMISSION_GRANTED
                if (granted) startListening() else microphone.launch(android.Manifest.permission.RECORD_AUDIO)
            },
        ) { search(query) }
        // The desktop's tabs over the results. They stay put while a tab
        // loads; only the results under them make way.
        if (results) SearchTabs(searchTab) { searchTab = it }
    }) {
        if (listing) {
            SuggestList(
                typed = query,
                recent = recent,
                found = found,
                loading = finding,
                onSearch = ::search,
                // A song just plays: the list stays as it was under Now
                // Playing, rather than giving way to a search behind it.
                // Anything else opens its page, so the list goes.
                onItem = {
                    if (it.videoId != null) {
                        keyboard?.hide()
                        actions.tap(it)
                    } else {
                        putAway()
                        tapped.tap(it)
                    }
                },
                onItemMenu = { tapped.menu(it) },
                state = suggestList,
            )
        } else if (!results) {
            // Nothing typed: the moods and genres, as Explore lists them.
            MoodsGrid(core, moodsList, onDownloads = { tapped.open(DOWNLOADS_ROUTE, null, "Downloads") }) { tapped.open(it.browseId ?: return@MoodsGrid, it.params, it.title) }
        } else {
            PageView(
                key = resultsKey,
                listState = resultsList,
                topWhileLoading = true,
                top = { PinnedSpace() },
                load = { withContext(Dispatchers.IO) { core.searchTab(words.orEmpty(), tab.toUInt()) } },
                more = { token -> withContext(Dispatchers.IO) { core.searchMore(token) } },
                actions = tapped,
                blank = if (tab == 0) Blank.SEARCH else Blank.SEARCH_TAB,
                empty = "No results for “${words.orEmpty()}”",
            )
        }
    }
}

/** The desktop's search tabs, in its order. */
private val SEARCH_TABS = listOf("All", "Songs", "Videos", "Albums", "Artists", "Playlists", "Podcasts")

/** The results' tabs, as chips like Home's: the one showing lit. */
@Composable
fun SearchTabs(picked: Int, onPick: (Int) -> Unit) {
    LazyRow(
        contentPadding = PaddingValues(horizontal = 16.dp),
        horizontalArrangement = Arrangement.spacedBy(8.dp),
        modifier = Modifier.padding(bottom = 4.dp),
    ) {
        items(SEARCH_TABS.size) { i ->
            val on = i == picked
            Chip(SEARCH_TABS[i], selected = on) { if (!on) onPick(i) }
        }
    }
}

@Composable
fun SearchBox(
    query: String,
    onChange: (String) -> Unit,
    onFocus: (Boolean) -> Unit,
    onListen: (() -> Unit)? = null,
    /** What the empty box says. */
    hint: String = "Search",
    /** Takes the cursor (and the keyboard) as it opens. */
    focus: Boolean = false,
    onSearch: () -> Unit,
) {
    val field = rememberFieldText(query, onChange)
    val focusing = remember { FocusRequester() }
    if (focus) LaunchedEffect(Unit) { focusing.requestFocus() }
    Row(
        Modifier.padding(horizontal = 16.dp, vertical = 12.dp).fillMaxWidth(),
        verticalAlignment = Alignment.CenterVertically,
    ) {
    Row(
        Modifier
            .weight(1f)
            .height(48.dp)
            .clip(Tonearm.tileShape)
            .background(Tonearm.island)
            .padding(start = 14.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Icon(Icons.search, tone = IconTone.Idle, role = IconRole.Small)
        Spacer(Modifier.width(12.dp))
        Box(Modifier.weight(1f)) {
            if (query.isEmpty()) {
                Text(hint, color = Tonearm.faint, fontFamily = Tonearm.font, fontSize = 16.sp)
            }
            BasicTextField(
                state = field,
                lineLimits = TextFieldLineLimits.SingleLine,
                textStyle = TextStyle(color = Tonearm.text, fontFamily = Tonearm.font, fontSize = 16.sp),
                cursorBrush = SolidColor(Tonearm.accent),
                keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search),
                onKeyboardAction = { onSearch() },
                modifier = Modifier.fillMaxWidth().focusRequester(focusing).onFocusChanged { onFocus(it.isFocused) },
            )
        }
        // An X while something is typed: empties the box and leaves the
        // cursor in it for the next search, as YouTube Music's.
        if (query.isNotEmpty()) {
            Box(
                Modifier.size(48.dp).clickable {
                    field.setTextAndPlaceCursorAtEnd("")
                    focusing.requestFocus()
                },
                contentAlignment = Alignment.Center,
            ) {
                CrossMark(Modifier.size(14.dp), Tonearm.dim)
            }
        } else {
            Spacer(Modifier.width(14.dp))
        }
    }
    // Names a song playing nearby, in its own button beside the box, in the
    // box's shape so the two read as one row.
    if (onListen != null) {
        Spacer(Modifier.width(8.dp))
        Box(
            Modifier.size(48.dp).clip(Tonearm.tileShape).background(Tonearm.island)
                .clickable(onClick = onListen),
            contentAlignment = Alignment.Center,
        ) {
            SoundBars(0.6f, Modifier.size(20.dp), Tonearm.text)
        }
    }
    }
}

/** An X of two strokes, for clearing a box. */
@Composable
fun CrossMark(modifier: Modifier, color: Color) {
    androidx.compose.foundation.Canvas(modifier) {
        val w = 2.dp.toPx()
        val cap = androidx.compose.ui.graphics.StrokeCap.Round
        drawLine(color, androidx.compose.ui.geometry.Offset(0f, 0f), androidx.compose.ui.geometry.Offset(size.width, size.height), w, cap)
        drawLine(color, androidx.compose.ui.geometry.Offset(size.width, 0f), androidx.compose.ui.geometry.Offset(0f, size.height), w, cap)
    }
}

// ------------------------------------------------------------------ pages

/** How a link to a person known only by name starts: `core.personPage`
 *  finds their page. */
internal const val PERSON = "artist-named:"

/** The skeleton that fits a page, from what its id says it is. */
private fun blankOf(id: String) = when {
    id.startsWith("UC") || id.startsWith("MPLAUC") || id.startsWith(PERSON) || id.startsWith("spotify:artist:") -> Blank.ARTIST
    id.startsWith("spotify:album:") || id.startsWith("MPREb") || id.startsWith("OLAK") || id.startsWith("upcoming:") -> Blank.ALBUM
    id.startsWith("VL") || id.startsWith("tonearm:liked-by:") -> Blank.PLAYLIST
    id.startsWith("spotify:") -> Blank.SPOTIFY
    else -> Blank.SHELVES
}

/** An album, artist or playlist, with a back arrow over it. A person known
 *  only by name can turn out to have no page: [onMissing], with what to say. */
@Composable
fun PageScreen(route: Route, core: Core, actions: Actions, libraryEpoch: Int, onMissing: (String) -> Unit, onBack: () -> Unit) {
    // An artist's whole list of top songs: its rows leave the artist out, as
    // the Popular songs they came from do.
    val songLine: ((Item) -> String)? = if (route.title == POPULAR_TITLE) ({ it.topSongLine }) else null
    // Unreached for want of a connection, the page below says so, and
    // brings the id with it once it loads.
    var pageId by remember(route.id) { mutableStateOf(route.id.takeUnless { it.startsWith(PERSON) }) }
    LaunchedEffect(route.id) {
        if (pageId != null) return@LaunchedEffect
        withContext(Dispatchers.IO) { runCatching { core.personPage(route.id) } }
            .onSuccess { pageId = it }
            .onFailure {
                val why = it.message ?: "Couldn't open this page"
                if (Connection.online && !isNetworkFailure(why)) onMissing(why)
            }
    }
    CompositionLocalProvider(LocalSongLine provides songLine) {
        PageView(
            // A library page loads again when something is saved or followed.
            // A playlist loads again when its collaboration or voting changed.
            key = when {
                isLibraryPage(route.id) -> route to libraryEpoch
                route.id.startsWith("VL") && CollabChanges.count > 0 -> route to CollabChanges.count
                else -> route
            },
            underStatusBar = true,
            load = {
                val id = withContext(Dispatchers.IO) { core.personPage(route.id) }
                pageId = id
                withContext(Dispatchers.IO) { core.browse(id, route.params) }
            },
            more = { token -> withContext(Dispatchers.IO) { core.more(token) } },
            actions = actions,
            pageId = pageId,
            pageParams = route.params,
            // What kind of page it is shows in its id, so its blanks fit
            // before anything has loaded; the rest keep their title up.
            blank = blankOf(route.id),
            standIn = if (blankOf(route.id) == Blank.ARTIST) ({ core.blankArtist(route.id, route.title) }) else null,
            // A page with art draws its title over the art once it is
            // there, so no title goes above it while it loads.
            topWhileLoading = blankOf(route.id) == Blank.SHELVES,
            top = { page ->
                // Pages without a header (a mood, a genre, "Show all") get
                // a title beside the back button, as Settings' pages: on
                // its line (the button is 40 tall, 8 below the status bar),
                // one line always, shrinking to 20sp before an ellipsis.
                if (page?.header == null) {
                    Box(
                        Modifier.statusBarsPadding().padding(start = 60.dp, end = 16.dp, top = 8.dp, bottom = 4.dp)
                            .heightIn(min = 40.dp),
                        contentAlignment = Alignment.CenterStart,
                    ) {
                        androidx.compose.foundation.text.BasicText(
                            page?.title?.ifEmpty { null } ?: route.title,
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
                }
            },
            onBack = onBack,
        )
    }
}
