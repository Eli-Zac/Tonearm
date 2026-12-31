package app.tonearm

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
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
import uniffi.tonearm_android.MenuPlace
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
    /** Says [text], with a button to do something about it. */
    fun offer(text: String, label: String, onClick: () -> Unit)
    /** Takes the song at this place out of the queue, with Undo. */
    fun removeFromQueue(at: Int)
    /** Opens Quick access's folders, to move a pin into one. */
    fun choosePinFolder(item: Item)
}

/** A long press: the item, and whether it was on the library, where the
 *  artists listed are followed. */
data class MenuRequest(
    val item: Item,
    val inLibrary: Boolean = false,
    val onPage: Boolean = false,
    /** The page it was opened over. */
    val page: String? = null,
    /** Opened from a card, which has a play button of its own. */
    val onCard: Boolean = false,
    /** Its place in the queue, when opened on a song up next there. */
    val queueIndex: Int? = null,
    /** Opened from Now Playing: the menu then offers Sound sync. */
    val nowPlaying: Boolean = false,
    /** Only Quick access's folders, to move its pin into one. */
    val placing: Boolean = false,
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

/** What the menu shows: its lines, or one of the lists they open. */
private enum class MenuList { Main, Artists, More, Folders }

/**
 * An item's menu, arranged by the core for both apps: three big buttons
 * whose places keep their meaning, a song's heart by its name, then the
 * lines. Opens from the bottom of the screen on a long press.
 */
@Composable
fun ItemMenu(request: MenuRequest, core: Core, host: MenuHost, onClose: () -> Unit) {
    var list by remember(request) { mutableStateOf(if (request.placing) MenuList.Folders else MenuList.Main) }
    // The item's page, for what the list it was in didn't say: whether it is
    // the user's own, saved or followed.
    var page by remember(request) { mutableStateOf<Header?>(null) }
    var looked by remember(request) { mutableStateOf(false) }
    // Saved or followed here, shown at once.
    var kept by remember(request) { mutableStateOf<Boolean?>(null) }
    val pageOf = page
    val item = request.item.let {
        val list = it.libraryPlaylist ?: pageOf?.playlistId?.takeIf { pageOf.saved != null } ?: return@let it
        it.copy(libraryPlaylist = list, saved = kept ?: if (it.libraryPlaylist != null) it.saved else pageOf?.saved == true)
    }
    val listId = item.browseId?.takeIf { it.startsWith("VL") && item.videoId == null }
    val edit = pageOf?.takeIf { listId != null && it.editable && it.playlistId != null && !it.banner }
    val own = edit != null || (listId != null && OwnPlaylists.has(listId))
    val followed = kept ?: (request.inLibrary || pageOf?.followed == true)
    // Only locks inside the core, so cheap enough to read as it opens.
    var albumLooked by remember(request) { mutableStateOf(false) }
    val menu = remember(request, item, own, followed, albumLooked) {
        val soundSync = request.nowPlaying && !CarLag.elsewhere
        core.menu(item, MenuPlace(request.page, followed, request.onPage, request.onCard, own, queued = request.queueIndex != null, soundSync, albumLooked))
    }
    // The album a search's song came without, for its name under Go to album.
    if (menu.lines.any { it.finding }) {
        LaunchedEffect(request) {
            runCatching { withContext(Dispatchers.IO) { core.albumOf(item) } }
            albumLooked = true
        }
    }
    val looks = item.videoId == null && core.signedIn() &&
        (listId != null || (item.kind == ItemKind.ARTIST && !request.inLibrary) || menu.buttons.any { it.action is MenuAction.Finding })
    if (looks) {
        LaunchedEffect(request) {
            page = item.browseId?.let { id ->
                runCatching { withContext(Dispatchers.IO) { core.browse(id, item.params) } }.getOrNull()?.header
            }?.also { h -> if (h.editable && !h.banner) h.playlistId?.let { OwnPlaylists.add(it) } }
            looked = true
        }
    }
    // Edit was pressed before its page was in: it opens once it is.
    var editing by remember(request) { mutableStateOf(false) }
    LaunchedEffect(editing, edit, looked) {
        if (!editing || (edit == null && !looked)) return@LaunchedEffect
        editing = false
        if (edit == null) return@LaunchedEffect host.run { "Couldn't open the playlist" }
        onClose()
        host.editPlaylist(edit)
    }
    val pick = menuPicker(item, core, host, onClose, onOpen = { list = it }) { action ->
        when (action) {
            is MenuAction.RemoveFromQueue -> request.queueIndex?.let(host::removeFromQueue)
            is MenuAction.Library -> {
                kept = action.save
                host.run {
                    runCatching { core.setSaved(action.playlist, action.save, item.title) }.onFailure { kept = !action.save }.getOrThrow()
                    host.libraryChanged()
                    null
                }
            }
            is MenuAction.Follow -> {
                kept = action.follow
                host.run {
                    runCatching { core.follow(action.channel, action.follow, item.title) }.onFailure { kept = !action.follow }.getOrThrow()
                    host.libraryChanged()
                    null
                }
            }
            is MenuAction.EditPlaylist -> editing = true
            else -> {}
        }
    }
    BackHandler(list != MenuList.Main && !request.placing) { list = MenuList.Main }
    // A list opened from the menu keeps the menu's height, so the sheet
    // stays where it is.
    var tall by remember(request) { mutableIntStateOf(0) }
    val sameHeight = Modifier.heightIn(min = with(LocalDensity.current) { tall.toDp() })
    SheetFrame(bottom = 8.dp) {
        MenuHeader(item, menu.like, core, host)
        SheetLine()
        key(list) {
            SheetScroll {
                when (list) {
                    MenuList.Main -> Column(Modifier.onSizeChanged { tall = it.height }) {
                        MenuButtons(menu.buttons, looked, pick)
                        Column(Modifier.padding(vertical = 6.dp)) {
                            // A collaborative playlist's song: its vote, first.
                            VoteEntries(item, core, host, onClose)
                            // Opening the item itself is what tapping it does.
                            val lines = menu.lines.filterNot { item.browseId != null && (it.action as? MenuAction.Browse)?.id == item.browseId }
                            lines.forEachIndexed { i, line ->
                                if (i > 0 && lines[i - 1].group != line.group) SheetLine(Modifier.padding(horizontal = MENU_EDGE, vertical = 6.dp))
                                MenuLineEntry(line, pick)
                            }
                        }
                    }
                    MenuList.Artists -> MenuSub("Go to artist", sameHeight, { list = MenuList.Main }) {
                        menu.artists.forEach { MenuLineEntry(it, pick) }
                    }
                    MenuList.More -> MenuSub("More", sameHeight, { list = MenuList.Main }) {
                        menu.more.forEach { MenuLineEntry(it, pick) }
                    }
                    MenuList.Folders -> MenuSub("Choose folder", sameHeight, if (request.placing) null else ({ list = MenuList.Main })) {
                        PinPlaces(item, core, host, onClose)
                    }
                }
            }
        }
    }
}

/** What the menu is of: its cover, its name and who it is by, and a song's
 *  heart, which leaves the menu open. */
@Composable
private fun MenuHeader(item: Item, like: MenuLine?, core: Core, host: MenuHost) {
    val id = item.videoId
    // On a playlist that votes: how many votes the song has.
    val votes = Votes.of(item)?.votes?.let { if (it == 1L) "1 vote" else "$it votes" }
    ItemHeader(item, votes, if (like != null && id != null) ({ LikeHeart(id, like, core, host) }) else null)
}

/** The item a sheet is about, over what the sheet has to say of it: its
 *  cover, its name and who it is by, with a button at the end. */
@Composable
internal fun ItemHeader(item: Item, note: String? = null, button: (@Composable () -> Unit)? = null) {
    // The button's icon, not the room around it, lines up with the edge.
    Row(
        Modifier.padding(start = 20.dp, end = if (button == null) 20.dp else 9.dp, top = 14.dp, bottom = 14.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Art(item.thumb, 48.dp, if (item.round()) CircleShape else Tonearm.artShape(48.dp))
        Column(Modifier.weight(1f).padding(start = 14.dp)) {
            Title(item.title, size = 16.sp)
            val length = item.duration.takeIf { it.isNotEmpty() && item.artist.isNotEmpty() }
            val after = listOfNotNull(length, note).joinToString("") { " • $it" }
            Row {
                // A long name is cut, never what is after it.
                Dim(item.artist.ifEmpty { item.subtitle }, 14.sp, modifier = Modifier.weight(1f, fill = false))
                if (after.isNotEmpty()) Dim(after, 14.sp)
            }
        }
        button?.invoke()
    }
}

@Composable
private fun LikeHeart(id: String, like: MenuLine, core: Core, host: MenuHost) {
    val playing = like.action is MenuAction.LikePlaying
    var set by remember(id) { mutableStateOf<Boolean?>(null) }
    var read by remember(id) { mutableStateOf(like.on) }
    if (!playing) {
        LaunchedEffect(id) {
            withContext(Dispatchers.IO) { runCatching { core.isLiked(id) }.getOrNull() }?.let { read = it }
        }
    }
    val liked = if (playing) LikeState.of(id) ?: like.on else set ?: read
    val words = if (liked) "Unlike" else "Like"
    Box(Modifier.semantics { contentDescription = words }) {
        HeroIcon(Icons.heart, filled = liked, tone = if (liked) IconTone.On else IconTone.Strong) {
            if (playing) return@HeroIcon host.toggleLike()
            set = !liked
            host.run {
                runCatching { core.setLiked(id, !liked) }.onFailure { set = liked }.getOrThrow()
                LikeState.note(id, !liked)
                null
            }
        }
    }
}

/** The menu's big buttons. One not known yet is a bone in its place, greyed
 *  if its page never says. */
@Composable
private fun MenuButtons(buttons: List<MenuLine>, looked: Boolean, pick: (MenuLine) -> Unit) {
    if (buttons.isEmpty()) return
    Row(
        Modifier.fillMaxWidth().padding(start = 20.dp, end = 20.dp, top = 14.dp, bottom = 4.dp),
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        for (button in buttons) {
            val finding = button.action is MenuAction.Finding
            if (finding && !looked) {
                Bone(Modifier.weight(1f).height(STACKED), Tonearm.iconShape)
                continue
            }
            PillButton(
                button.short,
                modifier = Modifier.weight(1f),
                icon = {
                    val tone = if (finding) IconTone.Off else if (button.on) IconTone.On else IconTone.Strong
                    Icon(glyph(button.icon), role = IconRole.Control, tone = tone, filled = button.on)
                },
                enabled = !finding,
                stacked = true,
                says = button.label,
            ) { pick(button) }
        }
    }
}

/** A list opened from the menu, in its place: its name, which goes [back],
 *  then its lines. */
@Composable
private fun MenuSub(name: String, modifier: Modifier, back: (() -> Unit)?, lines: @Composable () -> Unit) {
    Column(modifier.padding(vertical = 6.dp)) {
        if (back != null) {
            MenuEntry(Icons.left, name, back)
        } else {
            Title(name, size = 16.sp, modifier = Modifier.padding(horizontal = 22.dp, vertical = 13.dp))
        }
        lines()
    }
}

@Composable
private fun MenuLineEntry(line: MenuLine, pick: (MenuLine) -> Unit) {
    val opens = line.action is MenuAction.Artists || line.action is MenuAction.More
    MenuEntry(
        line.label,
        { pick(line) },
        subtitle = line.detail,
        finding = line.finding,
        trailing = if (!opens) null else ({ Icon(Icons.right, role = IconRole.Small, tone = IconTone.Idle) }),
    ) {
        Icon(glyph(line.icon), role = IconRole.Control, tone = IconTone.Idle, filled = line.icon == MenuIcon.MORE)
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
    MenuEntry(Icons.arrowUp, if (vote.mine == VoteMine.UP) "Take back vote up" else "Vote up") {
        onClose()
        Votes.press(item, true, core, host)
    }
    MenuEntry(Icons.arrowDown, if (vote.mine == VoteMine.DOWN) "Take back vote down" else "Vote down") {
        onClose()
        Votes.press(item, false, core, host)
    }
}

private fun glyph(icon: MenuIcon) = when (icon) {
    MenuIcon.PLAY -> Icons.play
    MenuIcon.SHUFFLE -> Icons.shuffle
    MenuIcon.PLAY_NEXT -> Icons.playNext
    MenuIcon.ADD_QUEUE -> Icons.addQueue
    MenuIcon.ADD_PLAYLIST -> Icons.addCircle
    MenuIcon.ARTIST -> Icons.artist
    MenuIcon.ALBUM -> Icons.album
    MenuIcon.RADIO -> Icons.radio
    MenuIcon.DOWNLOAD -> Icons.download
    MenuIcon.TRASH -> Icons.trash
    MenuIcon.HEART -> Icons.heart
    MenuIcon.OPEN -> Icons.open
    MenuIcon.LIBRARY -> Icons.library
    MenuIcon.CHECK -> Icons.checkCircle
    MenuIcon.PIN -> Icons.pin
    MenuIcon.EDIT -> Icons.edit
    MenuIcon.ORDER -> Icons.listNumbers
    MenuIcon.SWAP -> Icons.swap
    MenuIcon.SPEAKER -> Icons.speakerHigh
    MenuIcon.REPORT -> Icons.warningCircle
    MenuIcon.SHARE -> Icons.share
    MenuIcon.VOCALS -> Icons.lyrics
    MenuIcon.MORE -> Icons.dots
}

/** Does what a line or button says. What opens a list goes to [onOpen], and
 *  what depends on where the menu was opened, or stays in it, to [here]. */
@Composable
private fun menuPicker(
    item: Item,
    core: Core,
    host: MenuHost,
    onClose: () -> Unit,
    onOpen: (MenuList) -> Unit,
    here: (MenuAction) -> Unit,
): (MenuLine) -> Unit {
    // A page's title until it loads: the artist's or album's name.
    fun titleOf(id: String) = item.artists.firstOrNull { it.id == id }?.name
        ?: if (id == item.albumId) item.album else item.title
    val context = LocalContext.current.applicationContext
    val main = remember { android.os.Handler(android.os.Looper.getMainLooper()) }
    return pick@{ line ->
        when (line.action) {
            is MenuAction.Artists -> return@pick onOpen(MenuList.Artists)
            is MenuAction.More -> return@pick onOpen(MenuList.More)
            is MenuAction.MovePin -> return@pick onOpen(MenuList.Folders)
            // The button shows what they did.
            is MenuAction.Library, is MenuAction.Follow, is MenuAction.EditPlaylist -> return@pick here(line.action)
            else -> onClose()
        }
        when (val action = line.action) {
            is MenuAction.PlayNext -> host.run { core.playNext(item) }
            is MenuAction.AddToQueue -> host.run { core.addToQueue(item) }
            is MenuAction.PlayForAll -> host.run { core.partyPlayNow(item) }
            is MenuAction.SwapSong -> host.run { SwapSong.open = item.videoId?.let(core::partySwapOffer); null }
            // The item's own page opens as a tap opens it, with its params:
            // without them it was another page, cached apart, and Replay Mix
            // showed other songs than a tap did (issue #5).
            is MenuAction.Browse -> host.open(action.id, titleOf(action.id), item.params.takeIf { action.id == item.browseId })
            // Home's cards and search rows name no album: found first,
            // then opened on the main thread.
            is MenuAction.FindAlbum -> host.run {
                val album = core.albumOf(item) ?: return@run "No album found for ${item.title}"
                main.post { host.open(album.id, album.name) }
                null
            }
            is MenuAction.SongRadio -> host.play(playingFromRadio(item.title)) { core.playRadio(item) }
            is MenuAction.ArtistRadio -> host.play(playingFromArtist(item, action.id, false)) { core.playArtist(action.id, false) }
            is MenuAction.ArtistShuffle -> host.play(playingFromArtist(item, action.id, true)) {
                core.playArtist(action.id, true)
            }
            is MenuAction.Play -> host.play(playingFromItem(item)) { core.playCollection(item, false) }
            is MenuAction.Shuffle -> host.play(playingFromItem(item)) { core.playCollection(item, true) }
            is MenuAction.AddToPlaylist -> SaveTo.open = item
            is MenuAction.Download -> host.run { NoRoom.start { core.download(listOf(item), it) } }
            is MenuAction.RemoveDownload -> host.run {
                val told = core.removeDownload(item.videoId ?: return@run null)
                host.offer(told, "Undo") { host.run { core.undoRemoveDownload() } }
                null
            }
            // Its songs are fetched first, which takes a moment.
            is MenuAction.DownloadAll -> host.run { NoRoom.start { core.downloadCollection(item, it) } }
            is MenuAction.RemoveDownloads -> host.run {
                val told = core.removeDownloadList(action.id)
                if (!action.undo) return@run told
                host.offer("Removed ${item.title} from downloads", "Undo") { host.run { core.undoRemoveDownload() } }
                null
            }
            // The app opens Android's save screen: the menu is closing.
            is MenuAction.SaveToFile -> SongSaver.pending = item
            is MenuAction.Enhance -> host.run { core.enhanceVocals(item) }
            is MenuAction.EditOrder -> item.browseId?.let { EditOrder.flow.tryEmit(it.removePrefix("VL")) }
            is MenuAction.TogglePin -> host.run {
                val told = core.togglePin(item)
                QuickAccess.changed()
                Prefs.syncSoon(core)
                if (line.on) return@run told
                host.offer(told, "Choose folder") { host.choosePinFolder(item) }
                null
            }
            is MenuAction.SoundSync -> SoundSync.open = true
            // The clip is made and sent first, which takes a few seconds.
            is MenuAction.ShareTransition -> host.run {
                val link = core.sharePlayingTransition()
                main.post { TransitionShare.send(context, link) }
                "Making a link to the transition"
            }
            is MenuAction.ReportMix -> host.run {
                val mix = core.lastMix()
                when {
                    core.tonearmAccount() == null -> "Sign in to your Tonearm account to report a mix"
                    mix == null -> "There's no mix to report yet"
                    else -> {
                        main.post { MixReport.open = mix }
                        null
                    }
                }
            }
            is MenuAction.Share -> TransitionShare.send(context, action.link, "Share")
            else -> here(action)
        }
    }
}

/** Where a pin can go: Quick access, each of its folders and a new folder
 *  (named in place), a tick where it is now. Synced after, so it reaches the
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
    ArrivesAfter(read == null)
    val (here, folders) = read ?: (null to listOf("A folder", "Another one"))
    val name = naming
    if (name != null) {
        Column(Modifier.padding(horizontal = 20.dp, vertical = 14.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
            val requester = remember { androidx.compose.ui.focus.FocusRequester() }
            LaunchedEffect(Unit) { requester.requestFocus() }
            TextBox("Folder name", "Name the folder", name, modifier = Modifier.focusRequester(requester)) { naming = it }
            PillButton("Move", primary = true, modifier = Modifier.align(Alignment.End).alpha(if (name.isBlank()) 0.4f else 1f)) {
                if (name.isNotBlank()) done { core.pinTo(item, name.trim()) }
            }
        }
        return
    }
    Bones(read == null) { Column {
        MenuEntry(if (here == "") Icons.checkCircle else Icons.pin, "Quick access (no folder)") { done { core.pinTo(item, null) } }
        folders.forEach { folder ->
            MenuEntry(if (here == folder) Icons.checkCircle else Icons.library, folder) { done { core.pinTo(item, folder) } }
        }
        MenuEntry(Icons.edit, "New folder…") { naming = "" }
    } }
}

/** A menu's row, the song menu's, the sidebar's and [ChoiceSheet]'s: an
 *  icon, where its menu has them, its label
 *  (with a line under it when given), and [trailing] at the end (the
 *  sidebar's stealth switch). No box: rows sit straight on the sheet. */
@Composable
internal fun MenuEntry(
    label: String,
    onClick: () -> Unit,
    subtitle: String = "",
    finding: Boolean = false,
    trailing: (@Composable () -> Unit)? = null,
    icon: (@Composable () -> Unit)?,
) {
    Row(
        Modifier.fillMaxWidth().clickable(onClick = onClick).padding(horizontal = MENU_EDGE, vertical = 13.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        if (icon != null) {
            Box(Modifier.size(IconRole.Control.size), contentAlignment = Alignment.Center) { icon() }
            Spacer(Modifier.width(18.dp))
        }
        Column(Modifier.weight(1f)) {
            Title(label, size = 16.sp, weight = FontWeight.Medium)
            if (subtitle.isNotEmpty()) Bones(finding) { Dim(subtitle, 13.sp) }
        }
        trailing?.invoke()
    }
}

/** Where a menu's rows and its name start. */
internal val MENU_EDGE = 22.dp

/** A menu's row with an icon from the icon font. */
@Composable
internal fun MenuEntry(glyph: String, label: String, onClick: () -> Unit) =
    MenuEntry(label, onClick) { Icon(glyph, role = IconRole.Control, tone = IconTone.Idle) }
