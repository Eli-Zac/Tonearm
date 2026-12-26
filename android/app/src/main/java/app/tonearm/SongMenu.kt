package app.tonearm

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import uniffi.tonearm_android.Header
import uniffi.tonearm_android.Item
import uniffi.tonearm_android.ItemKind
import uniffi.tonearm_android.MenuAction
import uniffi.tonearm_android.MenuIcon
import uniffi.tonearm_android.MenuLine
import uniffi.tonearm_android.Song
import uniffi.tonearm_android.Trend
import uniffi.tonearm_android.Tonearm as Core
import uniffi.tonearm_android.SongVote
import uniffi.tonearm_android.VoteMine
import uniffi.tonearm_android.playingFromArtist
import uniffi.tonearm_android.playingFromItem
import uniffi.tonearm_android.playingFromRadio

/** What an item's menu needs from the app. */
interface MenuHost {
    /** Runs a call to the core off the main thread. What it returns, if
     *  anything, is shown to the user, as is any failure. */
    fun run(call: () -> String?)
    /** Starts something playing, and opens Now Playing over it, with
     *  `from` as its "Playing from" line. */
    fun play(from: uniffi.tonearm_android.PlayingFrom?, call: () -> Unit)
    /** Opens a page, leaving Now Playing if it is open. */
    fun open(id: String, title: String, params: String? = null)
    /** Likes or unlikes the song playing, as Now Playing's heart. */
    fun toggleLike()
    /** Something was saved to or taken out of the library, or an artist
     *  followed: the library shows it again. */
    fun libraryChanged()
    /** Opens Edit playlist for one of the user's own playlists. */
    fun editPlaylist(header: Header) {}
}

/** A long press: the item, and whether it was on the library, where the
 *  artists listed are followed. `edit` is the page's header when the menu
 *  is that of the user's own playlist, which offers Edit playlist. */
data class MenuRequest(
    val item: Item,
    val inLibrary: Boolean = false,
    val onPage: Boolean = false,
    val edit: Header? = null,
    /** Its place in the queue, when opened on a song up next there: the
     *  menu then offers Remove from queue. */
    val queueIndex: Int? = null,
    /** Opened from Now Playing: the menu then offers Sound sync. */
    val nowPlaying: Boolean = false,
)

/** A song's menu "Save to file…": the song waiting for Android's save
 *  screen, which the app opens (it outlives the menu), and the one whose
 *  save screen is open. */
object SongSaver {
    var pending by mutableStateOf<Item?>(null)
    var picked: Item? = null
}

/** A song in the queue, as the item its menu works on. */
fun Song.asItem() = Item(
    kind = ItemKind.SONG,
    title = title,
    subtitle = artist,
    thumb = cover,
    duration = duration,
    videoId = videoId,
    browseId = null,
    playlistId = null,
    params = null,
    artist = artist,
    album = album,
    explicit = false,
    artists = artists,
    albumId = albumId,
    libraryPlaylist = null,
    saved = false,
    color = null,
    trend = Trend.NONE,
)

/**
 * An item's menu, with the lines the desktop's right click menu offers,
 * which come from the core: a song's play next, queue, artists, album,
 * radios, like and add to playlist; an album's or playlist's play,
 * shuffle, artists, open and library; an artist's open, shuffle, radio
 * and follow. Opens from the bottom of the screen on a long press.
 */
@Composable
fun ItemMenu(request: MenuRequest, core: Core, host: MenuHost, onClose: () -> Unit) {
    val item = request.item
    // Pin to Quick access turns it into Quick access and its folders.
    var placing by remember(request) { mutableStateOf(false) }
    // Only locks inside the core, so cheap enough to read as it opens.
    val lines = remember(request) {
        // Opening the item itself is what tapping it does, so the menu has
        // no Open for it. From the page's own dots, Play and Shuffle are
        // already the header's buttons.
        core.menu(item, request.inLibrary).filterNot { line ->
            (item.browseId != null && (line.action as? MenuAction.Browse)?.id == item.browseId) ||
                (request.onPage && (line.action is MenuAction.Play || line.action is MenuAction.Shuffle))
        }
    }
    // A playlist held down in a list: whether it is the user's own, from its
    // page, for Edit playlist. One known to be theirs shows the entry at once.
    val listId = item.browseId?.takeIf { it.startsWith("VL") && item.videoId == null }
    var found by remember(request) { mutableStateOf<Header?>(null) }
    if (request.edit == null && listId != null) {
        LaunchedEffect(request) {
            found = runCatching { withContext(Dispatchers.IO) { core.browse(listId, null) } }
                .getOrNull()?.header
                ?.takeIf { it.editable && it.playlistId != null && !it.banner }
                ?.also { h -> h.playlistId?.let { OwnPlaylists.add(it) } }
        }
    }
    val edit = request.edit ?: found
    val ownList = edit != null || (request.edit == null && listId != null && OwnPlaylists.has(listId))
    SheetFrame(Tonearm.island, bottom = 8.dp) {
        Row(Modifier.padding(horizontal = 20.dp, vertical = 14.dp), verticalAlignment = Alignment.CenterVertically) {
            Art(item.thumb, 48.dp, if (item.round()) CircleShape else Tonearm.artShape(48.dp))
            Column(Modifier.weight(1f).padding(start = 14.dp)) {
                Title(item.title, size = 16.sp)
                // On a playlist that votes: how many votes the song has.
                val votes = Votes.of(item)?.votes?.let { if (it == 1L) "1 vote" else "$it votes" }
                val under = listOfNotNull(item.artist.ifEmpty { item.subtitle }.ifEmpty { null }, votes).joinToString(" • ")
                if (under.isNotEmpty()) Dim(under, 14.sp)
            }
        }
        SheetLine()
        SheetScroll(Tonearm.island) {
            if (placing) {
                PinPlaces(item, core, host, onClose)
            } else {
                // A song up next in the queue: first of all, it can go.
                request.queueIndex?.let { at ->
                    Column(Modifier.padding(top = 6.dp)) {
                        MenuEntry(Icons.trash, "Remove from queue") {
                            onClose()
                            host.run { core.removeFromQueue(at.toUInt()); null }
                        }
                        val swaps = remember(request) { item.videoId?.takeIf { core.partyCanSwap(it) } }
                        if (swaps != null) {
                            MenuEntry(Icons.swap, "Swap song") {
                                onClose()
                                host.run { SwapSong.open = core.partySwapOffer(swaps); null }
                            }
                        }
                    }
                }
                // A collaborative playlist's song: its vote, first.
                VoteEntries(item, core, host, onClose)
                // Add to playlist closes the menu for its own sheet.
                Entries(item, lines, core, host, onClose, onPlace = { placing = true }) {
                    onClose()
                    SaveTo.open = item
                }
                // Only while this phone plays it: elsewhere, its outputs aren't heard.
                if (request.nowPlaying && !CarLag.elsewhere) {
                    Column(Modifier.padding(bottom = 6.dp)) {
                        MenuEntry(Icons.speakerHigh, "Sound sync") {
                            onClose()
                            SoundSync.open = true
                        }
                    }
                }
                // The user's own playlist: everything about it (title,
                // description, visibility, voting, Collaborate, delete) in one
                // sheet, as the desktop's.
                if (ownList) {
                    Column(Modifier.padding(bottom = 6.dp)) {
                        MenuEntry(Icons.edit, "Edit playlist") {
                            // Still loading: it opens once the page is in.
                            val header = edit ?: return@MenuEntry
                            onClose()
                            host.editPlaylist(header)
                        }
                        // Only from the playlist's own page, whose songs it
                        // reorders in place; Liked Music keeps the order songs
                        // were liked in.
                        val id = (edit?.playlistId ?: listId)?.removePrefix("VL")?.takeIf { request.onPage }
                        if (id != null && id != "LM") {
                            MenuEntry(Icons.edit, "Edit order") {
                                onClose()
                                EditOrder.flow.tryEmit(id)
                            }
                        }
                    }
                }
            }
        }
    }
}

/**
 * Collaborative playlist songs' votes as cast on this phone, by the song's
 * place in its playlist: the rows' own are as the playlist was loaded.
 */
object Votes {
    private val cast = androidx.compose.runtime.mutableStateMapOf<String, SongVote>()

    private fun key(item: Item) = item.setVideoId ?: item.videoId ?: item.title

    /** The song's vote as it stands now, or null off a playlist that votes. */
    fun of(item: Item): SongVote? = cast[key(item)] ?: item.vote

    /** Up (`up` true) or down: shown at once, then cast, and put back with
     *  a word if YouTube Music doesn't take it. */
    fun press(item: Item, up: Boolean, core: Core, host: MenuHost) {
        val before = of(item) ?: return
        val key = key(item)
        cast[key] = core.votePressed(before, up)
        host.run {
            try {
                core.vote(before, up)
                null
            } catch (e: Exception) {
                android.os.Handler(android.os.Looper.getMainLooper()).post { cast[key] = before }
                e.message ?: "Couldn't vote"
            }
        }
    }
}

/** Vote up and Vote down on a collaborative playlist's song, each taking
 *  its vote back once cast. Nothing off a playlist that votes. */
@Composable
private fun VoteEntries(item: Item, core: Core, host: MenuHost, onClose: () -> Unit) {
    val vote = Votes.of(item) ?: return
    Column(Modifier.padding(top = 6.dp)) {
        MenuEntry(Icons.arrowUp, if (vote.mine == VoteMine.UP) "Take back vote up" else "Vote up") {
            onClose()
            Votes.press(item, true, core, host)
        }
        MenuEntry(Icons.arrowDown, if (vote.mine == VoteMine.DOWN) "Take back vote down" else "Vote down") {
            onClose()
            Votes.press(item, false, core, host)
        }
    }
}

private fun glyph(icon: MenuIcon) = when (icon) {
    MenuIcon.PLAY -> Icons.play
    MenuIcon.SHUFFLE -> Icons.shuffle
    MenuIcon.PLAY_NEXT -> Icons.playNext
    MenuIcon.ADD_QUEUE -> Icons.addQueue
    MenuIcon.ARTIST -> Icons.artist
    MenuIcon.ALBUM -> Icons.album
    MenuIcon.RADIO -> Icons.radio
    MenuIcon.DOWNLOAD -> Icons.download
    MenuIcon.TRASH -> Icons.trash
    MenuIcon.HEART -> Icons.heart
    MenuIcon.OPEN -> Icons.open
    MenuIcon.LIBRARY -> Icons.library
    MenuIcon.PIN -> Icons.pin
    MenuIcon.REPORT -> Icons.warningCircle
    MenuIcon.LINK -> Icons.link
    MenuIcon.VOCALS -> Icons.lyrics
}

@Composable
private fun Entries(
    item: Item,
    lines: List<MenuLine>,
    core: Core,
    host: MenuHost,
    onClose: () -> Unit,
    onPlace: () -> Unit,
    onPick: () -> Unit,
) {
    // A page's title until it loads: the artist's or album's name.
    fun titleOf(id: String) = item.artists.firstOrNull { it.id == id }?.name
        ?: if (id == item.albumId) item.album else item.title
    val context = androidx.compose.ui.platform.LocalContext.current.applicationContext
    fun pick(line: MenuLine) {
        when (val action = line.action) {
            is MenuAction.AddToPlaylist -> return onPick()
            is MenuAction.TogglePin -> return onPlace()
            else -> onClose()
        }
        when (val action = line.action) {
            is MenuAction.PlayNext -> host.run { core.playNext(item) }
            is MenuAction.AddToQueue -> host.run { core.addToQueue(item) }
            is MenuAction.PlayForAll -> host.run { core.partyPlayNow(item) }
            // The item's own page opens as a tap opens it, with its params:
            // without them it was another page, cached apart, and Replay Mix
            // showed other songs than a tap did (issue #5).
            is MenuAction.Browse -> host.open(action.id, titleOf(action.id), item.params.takeIf { action.id == item.browseId })
            // Home's cards and search rows name no album: found first,
            // then opened on the main thread.
            is MenuAction.FindAlbum -> host.run {
                val album = core.albumOf(item) ?: return@run "No album found for ${item.title}"
                android.os.Handler(android.os.Looper.getMainLooper()).post { host.open(album.id, album.name) }
                null
            }
            is MenuAction.SongRadio -> host.play(playingFromRadio(item.title)) { core.playRadio(item) }
            is MenuAction.ArtistRadio -> host.play(playingFromArtist(item, action.id, false)) { core.playArtist(action.id, false) }
            is MenuAction.ArtistShuffle -> host.play(playingFromArtist(item, action.id, true)) {
                core.playArtist(action.id, true)
            }
            is MenuAction.Like -> item.videoId?.let { id -> host.run { core.like(id); LikeState.note(id, true); "Liked ${item.title}" } }
            is MenuAction.LikePlaying -> host.toggleLike()
            is MenuAction.Play -> host.play(playingFromItem(item)) { core.playCollection(item, false) }
            is MenuAction.Shuffle -> host.play(playingFromItem(item)) { core.playCollection(item, true) }
            is MenuAction.Library -> host.run {
                core.setSaved(action.playlist, action.save, item.title).also { host.libraryChanged() }
            }
            is MenuAction.Follow -> host.run {
                core.follow(action.channel, action.follow, item.title).also { host.libraryChanged() }
            }
            is MenuAction.ToggleDownload -> host.run { core.toggleDownload(item) }
            // The app opens Android's save screen: the menu is closing.
            is MenuAction.SaveToFile -> SongSaver.pending = item
            is MenuAction.Enhance -> host.run { core.enhanceVocals(item) }
            // Its songs are fetched first, which takes a moment.
            is MenuAction.DownloadAll -> host.run { core.downloadCollection(item) }
            is MenuAction.RemoveDownloads -> host.run { core.removeDownloadList(action.id) }
            is MenuAction.AddToPlaylist -> {}
            // The clip is made and sent first, which takes a few seconds.
            is MenuAction.ShareTransition -> host.run {
                val link = core.sharePlayingTransition()
                android.os.Handler(android.os.Looper.getMainLooper()).post { TransitionShare.send(context, link) }
                "Making a link to the transition"
            }
            is MenuAction.ReportMix -> host.run {
                val mix = core.lastMix()
                when {
                    core.tonearmAccount() == null -> "Sign in to your Tonearm account to report a mix"
                    mix == null -> "There's no mix to report yet"
                    else -> {
                        android.os.Handler(android.os.Looper.getMainLooper()).post { MixReport.open = mix }
                        null
                    }
                }
            }
            is MenuAction.Share -> TransitionShare.send(context, action.link, "Share playlist")
            // The menu turned into `PinPlaces` instead.
            is MenuAction.TogglePin -> {}
        }
    }
    Column(Modifier.padding(vertical = 6.dp)) {
        lines.forEach { line -> MenuEntry(glyph(line.icon), line.label) { pick(line) } }
    }
}

/** Where a pin can go: Quick access, each of its folders, a new folder
 *  (named in place), and Unpin when it is pinned, a tick where it is now.
 *  Nothing pins until one is picked. Synced after, so the pin reaches the
 *  account's other devices. */
@Composable
private fun PinPlaces(item: Item, core: Core, host: MenuHost, onClose: () -> Unit) {
    // Where it is (null: not pinned, "": in no folder), and the folders.
    val read by produceState<Pair<String?, List<String>>?>(null, item) {
        value = withContext(Dispatchers.IO) {
            runCatching { (if (core.isPinned(item)) core.pinFolder(item) ?: "" else null) to core.pinFolders() }
                .getOrDefault(null to emptyList())
        }
    }
    var naming by remember(item) { mutableStateOf<String?>(null) }
    fun done(call: () -> String?) {
        onClose()
        host.run {
            call().also {
                QuickAccess.changed()
                Prefs.syncSoon(core)
            }
        }
    }
    val (here, folders) = read ?: return Loading(Modifier.fillMaxWidth().height(160.dp))
    val name = naming
    if (name != null) {
        Column(Modifier.padding(horizontal = 20.dp, vertical = 14.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
            val requester = remember { androidx.compose.ui.focus.FocusRequester() }
            LaunchedEffect(Unit) { requester.requestFocus() }
            TextBox("Folder name", "Name the folder", name, modifier = Modifier.focusRequester(requester)) { naming = it }
            PillButton("Pin", primary = true, modifier = Modifier.align(Alignment.End).alpha(if (name.isBlank()) 0.4f else 1f)) {
                if (name.isNotBlank()) done { core.pinTo(item, name.trim()) }
            }
        }
        return
    }
    Column(Modifier.padding(vertical = 6.dp)) {
        MenuEntry(if (here == "") Icons.checkCircle else Icons.pin, "Quick access (no folder)") { done { core.pinTo(item, null) } }
        folders.forEach { folder ->
            MenuEntry(if (here == folder) Icons.checkCircle else Icons.library, folder) { done { core.pinTo(item, folder) } }
        }
        MenuEntry(Icons.edit, "New folder…") { naming = "" }
        if (here != null) MenuEntry(Icons.trash, "Unpin") { done { core.togglePin(item) } }
    }
}

/** A menu's row, the song menu's and the sidebar's: an icon, its label
 *  (with a line under it when given), and [trailing] at the end (the
 *  sidebar's stealth switch). No box: rows sit straight on the sheet. */
@Composable
internal fun MenuEntry(
    label: String,
    onClick: () -> Unit,
    subtitle: String = "",
    trailing: (@Composable () -> Unit)? = null,
    icon: @Composable () -> Unit,
) {
    Row(
        Modifier.fillMaxWidth().clickable(onClick = onClick).padding(horizontal = 22.dp, vertical = 13.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Box(Modifier.size(IconRole.Control.size), contentAlignment = Alignment.Center) { icon() }
        Spacer(Modifier.width(18.dp))
        Column(Modifier.weight(1f)) {
            Title(label, size = 16.sp, weight = FontWeight.Medium)
            if (subtitle.isNotEmpty()) Dim(subtitle, 13.sp)
        }
        trailing?.invoke()
    }
}

/** A menu's row with an icon from the icon font. */
@Composable
internal fun MenuEntry(glyph: String, label: String, onClick: () -> Unit) =
    MenuEntry(label, onClick) { Icon(glyph, role = IconRole.Control, tone = IconTone.Idle) }
