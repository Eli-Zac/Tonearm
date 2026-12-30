package app.tonearm

import androidx.compose.foundation.Canvas
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.ui.draw.rotate
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.gestures.snapping.SnapPosition
import androidx.compose.foundation.gestures.snapping.rememberSnapFlingBehavior
import androidx.compose.foundation.pager.HorizontalPager
import androidx.compose.foundation.pager.PageSize
import androidx.compose.foundation.pager.PagerDefaults
import androidx.compose.foundation.pager.PagerSnapDistance
import androidx.compose.foundation.pager.PagerState
import androidx.compose.foundation.pager.rememberPagerState
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.foundation.clickable
import androidx.compose.animation.core.FastOutSlowInEasing
import androidx.compose.animation.core.LinearEasing
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.infiniteRepeatable
import androidx.compose.animation.core.rememberInfiniteTransition
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.tween
import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.slideInVertically
import androidx.compose.animation.slideOutVertically
import androidx.compose.animation.togetherWith
import androidx.compose.animation.core.RepeatMode
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.graphics.drawscope.rotate
import androidx.compose.ui.graphics.drawscope.scale
import androidx.compose.ui.graphics.vector.toPath
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.graphics.CompositingStrategy
import androidx.compose.ui.graphics.TransformOrigin
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.input.rememberTextFieldState
import androidx.compose.foundation.text.input.setTextAndPlaceCursorAtEnd
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.pulltorefresh.PullToRefreshDefaults
import androidx.compose.material3.pulltorefresh.pullToRefresh
import androidx.compose.material3.pulltorefresh.rememberPullToRefreshState
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.blur
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.RectangleShape
import androidx.compose.ui.graphics.Shape
import androidx.compose.ui.layout.ContentScale
import androidx.compose.animation.core.Animatable
import androidx.compose.runtime.saveable.listSaver
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.snapshotFlow
import kotlinx.coroutines.flow.first
import kotlin.math.roundToInt
import androidx.compose.ui.geometry.Size
import androidx.compose.runtime.derivedStateOf
import androidx.compose.ui.layout.layout
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.layout.positionInRoot
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.TextUnit
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import coil3.compose.AsyncImage
import kotlinx.coroutines.Dispatchers
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.interaction.collectIsPressedAsState
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.expandHorizontally
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.SizeTransform
import androidx.compose.animation.shrinkHorizontally
import androidx.compose.ui.graphics.StrokeCap
import androidx.lifecycle.repeatOnLifecycle
import uniffi.tonearm_android.isNetworkFailure
import uniffi.tonearm_android.Blank
import uniffi.tonearm_android.DjHeader
import uniffi.tonearm_android.DownloadStep
import uniffi.tonearm_android.Episode
import androidx.compose.ui.draw.clipToBounds
import kotlin.math.pow
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.painterResource
import uniffi.tonearm_android.ExplicitFound
import uniffi.tonearm_android.Header
import uniffi.tonearm_android.Item
import uniffi.tonearm_android.ItemKind
import uniffi.tonearm_android.Link
import uniffi.tonearm_android.MixRow
import uniffi.tonearm_android.Page
import uniffi.tonearm_android.Shelf
import uniffi.tonearm_android.ShelfLayout
import uniffi.tonearm_android.SpotifyMatches
import uniffi.tonearm_android.Trend

/** What a tap on an item does, decided as the desktop does. */
interface Actions {
    /** Signed in to YouTube Music. */
    val signedIn: Boolean get() = false
    /** Opens an album, artist or playlist page. */
    fun open(id: String, params: String?, title: String)
    /** Reads a page without opening it (an artist's whole list of top
     *  songs, say). Blocks on the network: call off the main thread. */
    fun browse(id: String, params: String?): Page? = null
    /** How many songs an artist's page of the listener's liked songs has,
     *  null when they can't be read. Blocks on the network. */
    fun likedCount(page: String): UInt? = null
    /** A song in a list: plays the list from it. `all` is the list's own Play
     *  button, which asks a Party's guest how much of it to add. */
    fun playList(items: List<Item>, index: Int, all: Boolean = false)
    /** A song on a playlist page, retaining that playlist as queue source. */
    fun playListFromPlaylist(items: List<Item>, index: Int, playlistId: String, all: Boolean = false) = playList(items, index, all)
    /** The list playing was sorted: the queue takes its songs' new order. */
    fun followOrder(items: List<Item>) {}
    /** A Spotify playlist: from a row, or with none from its start. */
    fun spotifyPlay(id: String, index: Int?, shuffle: Boolean) {}
    fun spotifyMatches(id: String, seen: UInt): SpotifyMatches? = null
    /** A song card: plays it, then its radio. */
    fun playRadio(item: Item)
    /** A card's play button: plays the album, playlist, artist or mix. */
    fun playItem(item: Item)
    /** An artist's shuffle or radio. */
    fun playWatch(item: Item)
    /** An item's menu, on a long press. */
    fun menu(item: Item)
    /** The menu of a card with a play button of its own. */
    fun cardMenu(item: Item) = menu(item)
    /** A song row swiped right: into the queue, after the songs queued
     *  by hand. */
    fun addToQueue(item: Item) {}
    /** A song row swiped left on one of the user's playlists, and the
     *  question answered yes: takes that copy out. Blocks; says what to
     *  tell the user. */
    fun removeFromPlaylist(playlistId: String, item: Item): String = ""
    /** Edit order's Save: the songs' places (`setVideoId`s) as the page has
     *  them and as they should be. Blocks; throws when it fails. */
    fun reorderPlaylist(playlistId: String, before: List<String>, after: List<String>) {}
    /** A page's own menu, from its dots, saying whether its artist is
     *  followed so the menu offers Follow or Unfollow to match. */
    fun pageMenu(item: Item, followed: Boolean) = menu(item)
    /** The video id playing, to mark its row. */
    val playing: String?
    /** The first song of a mix preview on its way, from the tap until it
     *  plays here or on the device this one controls: its row's play
     *  button spins meanwhile. */
    val mixStarting: String? get() = null
    /** Whether that song is playing now rather than paused, so its play
     *  button's bars move. */
    val playingNow: Boolean get() = false
    /** Pauses the song playing, or plays it on: a play button on what is
     *  already playing, as the desktop's. */
    fun togglePlay() {}
    /** An album's moving cover as a local file, when it has one and
     *  Settings lets pages move. Blocks. */
    fun albumMotion(album: String, artist: String, firstSong: String): String? = null
    /** The same for the artist whose page is [id], by the [songs] on it. */
    fun artistMotion(id: String, name: String, songs: List<Item>): String? = null
    /** Whether Settings lets pages move: Tonearm Mixes' strips drift when it does. */
    fun movingPages(): Boolean = true
    /** Saves an album or playlist to the library, or takes it out. */
    fun setSaved(playlistId: String, save: Boolean, title: String) {}
    /** Reads or changes a playlist's persistent mix mode. */
    fun playlistMixEnabled(playlistId: String): Boolean = false
    /** The same by a page's id, quick enough to lay the page out by. */
    fun playlistMixes(pageId: String): Boolean = false
    fun setPlaylistMix(playlistId: String, on: Boolean, onComplete: () -> Unit = {}) = onComplete()
    /** Tempo, key and transition labels for the songs of a mixed playlist. */
    fun mixRows(playlistId: String, songs: List<Item>): List<MixRow> = emptyList()
    /** Goes up whenever an analysis starts, moves on or finishes. */
    fun analysisVersion(): ULong = 0uL
    /** Opens the editor for the transition from one song into the next. */
    fun editMix(from: Item, to: Item) {}
    /** Plays the transition from one song into the next, from just before
     *  it starts, as the desktop's play button beside the chip does. */
    fun previewMix(from: Item, to: Item, rest: List<Item>) {}
    /** Follows an artist, or stops. */
    fun follow(channelId: String, follow: Boolean, name: String) {}
    /** Tells the user something, in a toast. */
    fun notify(text: String) {}
    /** "Recommended" under a playlist of the user's own, as the desktop's:
     *  songs like `songs` (video ids), none of them nor `shown`. Blocks. */
    fun recommended(songs: List<String>, shown: List<String>): List<Item> = emptyList()
    /** Adds a song to one of the user's playlists. Blocks; throws when it
     *  doesn't go in. */
    fun addToPlaylistNow(playlistId: String, item: Item) {}
    /** Saves songs on the phone, to play offline. */
    fun download(items: List<Item>) {}
    /** Saves every song of an album or playlist, fetched first. */
    fun downloadCollection(item: Item) {}
    /** Deletes these songs' downloads. */
    fun removeDownloads(videoIds: List<String>) {}
    /** Lets go of an album or playlist downloaded whole, by its page id. */
    fun removeDownloadList(pageId: String) {}
    /** An album, artist or playlist page was opened from a card or row:
     *  the history remembers it for the profile. */
    fun opened(item: Item) {}
    /** A collaborative playlist's member avatars: its Collaborate sheet. */
    fun collaborate(playlistId: String, title: String) {}
    /** Edit playlist, for the user's own playlist: its page's pen button. */
    fun editPlaylist(header: Header) {}
}

/** These actions for the results under a search box: anything played,
 *  opened or given its menu there first puts the keyboard away (`putAway`),
 *  as Search's results and a page's search do. */
fun Actions.puttingAway(putAway: () -> Unit): Actions {
    val actions = this
    return object : Actions by actions {
        override fun open(id: String, params: String?, title: String) { putAway(); actions.open(id, params, title) }
        override fun playList(items: List<Item>, index: Int, all: Boolean) { putAway(); actions.playList(items, index, all) }
        override fun playListFromPlaylist(items: List<Item>, index: Int, playlistId: String, all: Boolean) {
            putAway()
            actions.playListFromPlaylist(items, index, playlistId, all)
        }
        override fun spotifyPlay(id: String, index: Int?, shuffle: Boolean) { putAway(); actions.spotifyPlay(id, index, shuffle) }
        override fun playRadio(item: Item) { putAway(); actions.playRadio(item) }
        override fun playItem(item: Item) { putAway(); actions.playItem(item) }
        override fun playWatch(item: Item) { putAway(); actions.playWatch(item) }
        override fun menu(item: Item) { putAway(); actions.menu(item) }
        override fun cardMenu(item: Item) { putAway(); actions.cardMenu(item) }
    }
}

/** A tap on a card or row that isn't a song in a list. */
fun Actions.tap(item: Item) {
    when {
        item.videoId != null -> playRadio(item)
        item.browseId != null -> {
            opened(item)
            open(item.browseId!!, item.params, item.title)
        }
        item.playlistId != null -> playItem(item)
    }
}

// ------------------------------------------------------------------ text

@Composable
fun Title(text: String, size: TextUnit = 16.sp, color: Color = Tonearm.text, weight: FontWeight = FontWeight.SemiBold, lines: Int = 1, align: TextAlign? = null, modifier: Modifier = Modifier) {
    Text(text, modifier = modifier, bone = true, color = color, textAlign = align, fontFamily = Tonearm.font, fontWeight = weight,
        fontSize = size, maxLines = linesFor(lines), overflow = TextOverflow.Ellipsis, lineHeight = size * 1.25f)
}

@Composable
fun Dim(text: String, size: TextUnit = 14.sp, lines: Int = 1, modifier: Modifier = Modifier) {
    Text(text, modifier = modifier, bone = true, color = Tonearm.dim, fontFamily = Tonearm.font, fontSize = size,
        maxLines = linesFor(lines), overflow = TextOverflow.Ellipsis, lineHeight = size * 1.3f)
}

/** What was given three lines or more is a sentence, to be read to its end:
 *  it gets as many more as a larger text size takes. */
@Composable
private fun linesFor(lines: Int): Int =
    if (lines < 3) lines else kotlin.math.ceil(lines * LocalDensity.current.fontScale.coerceAtLeast(1f)).toInt()

/** A picture that fills its box: a bone until it is here, then it fades in.
 *  One that couldn't come is a note on a tile, and loads again once the phone
 *  is back online. [steady]: without the bone and the fade, over another.
 *  [within]: what comes with the picture, as the ground behind it, so its bone
 *  is the same shade as every other. */
@Composable
fun Picture(model: Any?, modifier: Modifier = Modifier.fillMaxSize(), steady: Boolean = false, within: Modifier = Modifier, onState: (coil3.compose.AsyncImagePainter.State) -> Unit = {}) {
    var failed by remember(model) { mutableStateOf(false) }
    var attempt by remember(model) { mutableIntStateOf(0) }
    val here = remember(model) { booleanArrayOf(model == null) }
    val come = remember(model) { { here[0] } }
    val again = { failed = false; here[0] = false; attempt++ }
    RetryOnline(failed) { again() }
    // Two more tries before the note, a bone until then.
    val retries = attempt < 2 && Connection.online
    LaunchedEffect(failed) {
        if (!failed || !retries) return@LaunchedEffect
        kotlinx.coroutines.delay(1500L * (attempt + 1))
        again()
    }
    key(attempt) {
        AsyncImage(
            model = model,
            error = if (steady) null else painterResource(R.drawable.no_cover),
            fallback = null,
            contentDescription = null,
            contentScale = ContentScale.Crop,
            onSuccess = { failed = false; here[0] = true; onState(it) },
            onError = { failed = model != null; here[0] = !failed || !retries; onState(it) },
            modifier = (if (steady) modifier else modifier.coming(here = come)).then(within),
        )
    }
}

/** The thin line every cover and face has just inside its edge, so a dark one
 *  still ends somewhere on a black page. Not for one that runs to the edges
 *  of what it is on (`RectangleShape`). */
fun Modifier.outlined(shape: Shape): Modifier =
    if (shape === androidx.compose.ui.graphics.RectangleShape) this else border(1.dp, Tonearm.outline, shape)

@Composable
fun Art(url: String?, size: Dp, shape: Shape = Tonearm.artShape(size), modifier: Modifier = Modifier, width: Dp = size) {
    Box(modifier.size(width, size).clip(shape).outlined(shape)) {
        Picture(url?.ifEmpty { null }, Modifier.matchParentSize(), within = Modifier.background(Tonearm.raised))
    }
}

/** What a row says under its title, worded by the core's `item_line`. An
 *  item made here, from the playing song, has only its artist. */
fun Item.line(): String = rowLine.ifEmpty { artist.ifEmpty { subtitle } }

fun Item.round(): Boolean = kind == ItemKind.ARTIST

/** How song rows write the line under their title, where a list wants its
 *  own (an artist's top songs leave the artist out). Null: their usual. */
val LocalSongLine = androidx.compose.runtime.staticCompositionLocalOf<((Item) -> String)?> { null }

/** The title used for an artist's top songs, and the page their arrow opens. */
const val POPULAR_TITLE = "Popular songs"

/** The countdown to `releaseAt` (ms since 1970), as the desktop's: a card
 *  with the day it comes out in small capitals over four tiles, days,
 *  hours, minutes and seconds, ticking each second. The digits keep one
 *  width, so nothing shifts as they change. */
@Composable
fun Countdown(releaseAt: Long) {
    val now by produceState(System.currentTimeMillis(), releaseAt) {
        while (true) {
            value = System.currentTimeMillis()
            kotlinx.coroutines.delay(1000L - value % 1000L)
        }
    }
    val day = remember(releaseAt) {
        runCatching {
            java.time.Instant.ofEpochMilli(releaseAt).atZone(java.time.ZoneId.systemDefault())
                .format(java.time.format.DateTimeFormatter.ofPattern("EEEE d MMMM yyyy", java.util.Locale.ENGLISH))
        }.getOrDefault("")
    }
    val left = ((releaseAt - now) / 1000).coerceAtLeast(0)
    val tiles = listOf(
        left / 86_400 to "DAYS",
        left % 86_400 / 3600 to "HRS",
        left % 3600 / 60 to "MIN",
        left % 60 to "SEC",
    )
    Column(
        Modifier
            .padding(top = 12.dp)
            .fillMaxWidth()
            .clip(Tonearm.tileShape)
            .background(Tonearm.island)
            .padding(horizontal = 16.dp, vertical = 14.dp),
    ) {
        Text(
            if (left == 0L) "OUT NOW" else "OUT ${day.uppercase()}",
            color = Tonearm.dim, fontFamily = Tonearm.font, fontSize = 11.sp, fontWeight = FontWeight.SemiBold,
            letterSpacing = 1.2.sp, maxLines = 1, overflow = TextOverflow.Ellipsis,
        )
        Spacer(Modifier.height(8.dp))
        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.Top) {
            tiles.forEachIndexed { i, (value, unit) ->
                if (i > 0) {
                    Text(
                        ":", color = Tonearm.faint, fontFamily = Tonearm.font, fontSize = 28.sp,
                        fontWeight = FontWeight.Bold, modifier = Modifier.padding(horizontal = 2.dp),
                    )
                }
                Column(Modifier.weight(1f), horizontalAlignment = Alignment.CenterHorizontally) {
                    Text(
                        if (i == 0) value.toString() else "%02d".format(value),
                        color = Tonearm.text, fontFamily = Tonearm.font, fontSize = 30.sp,
                        fontWeight = FontWeight.ExtraBold, maxLines = 1,
                        style = TextStyle(fontFeatureSettings = "tnum"),
                    )
                    Text(
                        unit, color = Tonearm.dim, fontFamily = Tonearm.font, fontSize = 10.sp,
                        fontWeight = FontWeight.SemiBold, letterSpacing = 1.sp,
                    )
                }
            }
        }
    }
}

// ------------------------------------------------------------------ rows

/**
 * A row of a list: art, then a title over one dim line, then whatever the
 * list adds at its end. The one layout every list's rows share, as the
 * desktop's `ArtRow`: [ItemRow] builds on it, and so do the queue's and the
 * friends' rows. [lineStart] goes before the line's words (marks, the E),
 * [under] below the line (a friend's Party line), [end] after the words.
 */
@Composable
fun ArtRow(
    title: String,
    line: String,
    art: @Composable () -> Unit,
    modifier: Modifier = Modifier,
    /** What is playing: its title in the accent colour. */
    current: Boolean = false,
    /** Smaller words, for two rows side by side. */
    compact: Boolean = false,
    lineStart: @Composable RowScope.() -> Unit = {},
    under: @Composable ColumnScope.() -> Unit = {},
    end: @Composable RowScope.() -> Unit = {},
) {
    Row(Modifier.comesIn().then(modifier).fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
        art()
        Column(Modifier.weight(1f).padding(start = if (compact) 10.dp else 14.dp)) {
            Title(title, if (compact) 14.sp else 16.sp, color = if (current) Tonearm.accent else Tonearm.text)
            if (line.isNotEmpty()) {
                Row(Modifier.padding(top = if (compact) 0.dp else 2.dp), verticalAlignment = Alignment.CenterVertically) {
                    lineStart()
                    Dim(line, if (compact) 12.sp else 14.sp)
                }
            }
            under()
        }
        end()
    }
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
fun ItemRow(
    item: Item, playing: Boolean, onClick: () -> Unit, onPlay: (() -> Unit)? = null, rank: Int = 0,
    /** A playlist's song, laid out as Spotify's: the download mark and E
     *  in the line under the title, who added it (or who a Blend or Taste
     *  match has it for) at the right, then ⋮ opening [onMenu]. */
    onMenu: (() -> Unit)? = null,
    /** Whether that row shows who added it (`showsAdders`). */
    adders: Boolean = true,
) {
    if (onMenu != null) {
        PlaylistSongRow(item, playing, onClick, onPlay, onMenu, rank, adders)
        return
    }
    ArtRow(
        item.title,
        LocalSongLine.current?.invoke(item) ?: item.line(),
        art = {
            if (rank > 0) Rank(rank, item.trend, playing)
            ItemArt(item, playing)
        },
        modifier = Modifier
            .combinedClickable(onClick = onClick, onLongClick = onPlay)
            // A song not out yet: greyed, as Apple Music's pre-release
            // tracks.
            .graphicsLayer { alpha = if (item.unreleased) 0.4f else 1f }
            .padding(horizontal = 16.dp, vertical = 7.dp),
        current = playing,
        lineStart = {
            // On a collaborative playlist: who added it, as YouTube
            // Music's small avatar before the line.
            item.addedBy.firstOrNull()?.let {
                Art(it, 16.dp, CircleShape, Modifier.padding(end = 6.dp))
            }
            ItemMarks(item)
        },
        end = {
            // A song's download slot, kept whether or not it is saved, as the
            // desktop's rows: saved, downloading, or empty.
            item.videoId?.let { DownloadMark(it) }
            if (item.duration.isNotEmpty()) {
                Dim(item.duration, 13.sp, modifier = Modifier.padding(start = 8.dp))
            }
        },
    )
}

/** An item's art in a row: round for an artist, 16:9 for a video in
 *  search, with the bars over it while its song plays. */
@Composable
internal fun ItemArt(item: Item, playing: Boolean) {
    PlayingArt(item.thumb, 50.dp, if (item.round()) CircleShape else Tonearm.artShape(50.dp),
        playing = playing && item.videoId != null, width = if (item.wide) 89.dp else 50.dp)
}

/** The marks before an item's line: mixed, explicit, then which version of
 *  the song it is. */
@Composable
private fun ItemMarks(item: Item) {
    if (item.mixed) MixedMark()
    if (item.videoId?.let { ExplicitSongs.found[it] } ?: item.explicit) SongBadge("E")
    if (item.version.isNotEmpty()) SongBadge(item.version)
}

/** Songs found to be explicit, or not, after their row was shown. */
object ExplicitSongs : ExplicitFound {
    val found = mutableStateMapOf<String, Boolean>()

    override fun found(videoId: String, explicit: Boolean) {
        found[videoId] = explicit
    }
}

/** A playlist's song as Spotify lays it out (see [ItemRow]'s `onMenu`),
 *  its length after the artists. A collaborative playlist's votes are in
 *  its menu (`VoteEntries`), where they take no room from the title. */
@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun PlaylistSongRow(
    item: Item, playing: Boolean, onClick: () -> Unit, onPlay: (() -> Unit)?, onMenu: () -> Unit,
    rank: Int, adders: Boolean,
) {
    ArtRow(
        item.title,
        listOf(LocalSongLine.current?.invoke(item) ?: item.line(), item.duration).filter { it.isNotEmpty() }.joinToString(" • "),
        art = {
            if (rank > 0) Rank(rank, item.trend, playing)
            ItemArt(item, playing)
        },
        modifier = Modifier
            .combinedClickable(onClick = onClick, onLongClick = onPlay)
            .graphicsLayer { alpha = if (item.unreleased) 0.4f else 1f }
            .padding(start = 16.dp, top = 7.dp, bottom = 7.dp),
        current = playing,
        lineStart = {
            ItemMarks(item)
            item.videoId?.let { InlineDownloadMark(it) }
        },
    ) {
        if (adders && item.addedBy.isNotEmpty()) {
            // The faces open who they are, as Spotify's card.
            var showPeople by remember { mutableStateOf(false) }
            AvatarStack(
                item.addedBy, size = 24.dp,
                modifier = Modifier.padding(start = 6.dp).clip(Tonearm.barShape)
                    .clickable { showPeople = true }.padding(4.dp),
            )
            if (showPeople) SongPeople(item) { showPeople = false }
        }
        Box(
            Modifier.size(44.dp).clip(Tonearm.iconShape).clickable(onClick = onMenu),
            contentAlignment = Alignment.Center,
        ) {
            // Spotify's ⋮: the three dots stood upright.
            Icon(Icons.dots, role = IconRole.Control, tone = IconTone.Idle, filled = true, modifier = Modifier.rotate(90f))
        }
        Spacer(Modifier.width(4.dp))
    }
}

/** A podcast's episode on its show's page, as Spotify lays one out: its
 *  picture and title, two lines of its description, its date and length,
 *  then ⋮, download, Add to playlist and play along the bottom, parted
 *  from the next by a line. */
@Composable
fun EpisodeRow(item: Item, episode: Episode, actions: Actions, onClick: () -> Unit) {
    val playing = item.videoId != null && item.videoId == actions.playing
    Column(Modifier.fillMaxWidth().clickable(onClick = onClick).padding(start = 16.dp, end = 16.dp, top = 14.dp)) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            PlayingArt(item.thumb, 63.dp, Tonearm.artShape(63.dp), playing = playing, width = 112.dp)
            Title(
                item.title, color = if (playing) Tonearm.accent else Tonearm.text, lines = 2,
                modifier = Modifier.weight(1f).padding(start = 14.dp),
            )
        }
        if (episode.about.isNotEmpty()) Dim(episode.about, lines = 2, modifier = Modifier.padding(top = 10.dp))
        if (episode.line.isNotEmpty()) {
            Title(episode.line, size = 13.sp, weight = FontWeight.Normal, modifier = Modifier.padding(top = 4.dp))
        }
        Row(Modifier.fillMaxWidth().padding(top = 4.dp, bottom = 10.dp), verticalAlignment = Alignment.CenterVertically) {
            Spacer(Modifier.weight(1f))
            EpisodeButton({ actions.menu(item) }) {
                Icon(Icons.dots, role = IconRole.Control, tone = IconTone.Idle, filled = true, modifier = Modifier.rotate(90f))
            }
            item.videoId?.let { id ->
                val (saved, busy) = downloadOf(id)
                EpisodeButton({ if (saved) actions.removeDownloads(listOf(id)) else actions.download(listOf(item)) }) {
                    when {
                        saved -> Icon(Icons.download, role = IconRole.Control, filled = true, tone = IconTone.On)
                        busy != null -> DownloadRing(busy, IconRole.Control)
                        else -> Icon(Icons.download, role = IconRole.Control, tone = IconTone.Idle)
                    }
                }
                EpisodeButton({ SaveTo.open = item }) { SaveCircle(false, tone = IconTone.Idle) }
            }
            Spacer(Modifier.width(8.dp))
            if (playing) {
                Box(
                    Modifier.size(44.dp).clip(CircleShape).background(Tonearm.text).clickable { actions.togglePlay() },
                    contentAlignment = Alignment.Center,
                ) { PlayingBars(actions.playingNow, color = Tonearm.bg) }
            } else {
                RoundButton(Icons.play, size = 44.dp, onClick = onClick)
            }
        }
        Box(Modifier.fillMaxWidth().height(1.dp).background(Tonearm.line))
    }
}

/** One of an episode row's buttons, a thumb's size. */
@Composable
private fun EpisodeButton(onClick: () -> Unit, icon: @Composable () -> Unit) {
    Box(Modifier.size(44.dp).clip(Tonearm.iconShape).clickable(onClick = onClick), contentAlignment = Alignment.Center) { icon() }
}

/** Who a playlist's song is from, as Spotify's card over a dimmed page:
 *  the cover, the song, then each person's face and name with what they
 *  did (listened, for a Blend; added it, otherwise), and Dismiss under it. */
@Composable
private fun SongPeople(item: Item, onDismiss: () -> Unit) {
    androidx.compose.ui.window.Dialog(
        onDismissRequest = onDismiss,
        properties = androidx.compose.ui.window.DialogProperties(usePlatformDefaultWidth = false),
    ) {
        Column(
            Modifier.fillMaxWidth().padding(horizontal = 36.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
        ) {
            Column(
                Modifier.fillMaxWidth().widthIn(max = 420.dp).clip(Tonearm.panelShape)
                    .background(Tonearm.raised).padding(20.dp),
            ) {
                val cover = remember(item.thumb) { uniffi.tonearm_android.artAt(item.thumb, 600u) }
                androidx.compose.foundation.layout.BoxWithConstraints(Modifier.fillMaxWidth()) {
                    Art(cover, maxWidth, Tonearm.artShape(maxWidth))
                }
                Text(
                    item.title, color = Tonearm.text, fontSize = 18.sp, fontWeight = FontWeight.Bold,
                    textAlign = TextAlign.Center, maxLines = 2, overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.fillMaxWidth().padding(top = 16.dp),
                )
                Text(
                    item.line(), color = Tonearm.dim, fontSize = 14.sp,
                    textAlign = TextAlign.Center, maxLines = 2, overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.fillMaxWidth().padding(top = 4.dp, bottom = 8.dp),
                )
                item.addedBy.forEachIndexed { index, face ->
                    // Spotify says why for each ("Listened to this artist");
                    // a collaborative playlist's people added it.
                    val did = item.addedByNotes.getOrNull(index)?.ifEmpty { null } ?: "Added this song"
                    Row(Modifier.fillMaxWidth().padding(top = 12.dp), verticalAlignment = Alignment.CenterVertically) {
                        Art(face, 52.dp, CircleShape)
                        Column(Modifier.weight(1f).padding(start = 14.dp)) {
                            val name = item.addedByNames.getOrNull(index).orEmpty()
                            if (name.isNotEmpty()) {
                                Text(name, color = Tonearm.text, fontSize = 16.sp, fontWeight = FontWeight.Bold,
                                    maxLines = 1, overflow = TextOverflow.Ellipsis)
                            }
                            Text(did, color = Tonearm.dim, fontSize = 13.sp, maxLines = 1)
                        }
                    }
                }
            }
            Text(
                "Dismiss", color = Tonearm.text, fontSize = 16.sp, fontWeight = FontWeight.Bold,
                modifier = Modifier.padding(top = 20.dp).clip(Tonearm.iconShape)
                    .clickable(onClick = onDismiss).padding(horizontal = 20.dp, vertical = 10.dp),
            )
        }
    }
}

/** A song's download mark inside its line, as Spotify's green arrow:
 *  only there once saved, or as a ring while it downloads. */
@Composable
private fun InlineDownloadMark(videoId: String) {
    val (saved, busy) = downloadOf(videoId)
    when {
        saved -> Box(Modifier.padding(end = 6.dp)) {
            Icon(Icons.download, role = IconRole.Small, filled = true, tone = IconTone.On)
        }
        busy != null -> Box(Modifier.padding(end = 6.dp)) { DownloadRing(busy, IconRole.Small) }
    }
}

/** Faces side by side, each over the last, ringed in the page's colour, as
 *  Spotify shows a Blend's listeners beside a song. */
@Composable
fun AvatarStack(urls: List<String>, size: androidx.compose.ui.unit.Dp, modifier: Modifier = Modifier, most: Int = 3) {
    val shown = urls.take(most)
    val step = size * 0.6f
    Box(modifier.width(size + step * (shown.size - 1)).height(size)) {
        shown.forEachIndexed { index, url ->
            Box(
                Modifier.offset(x = step * index).size(size).clip(CircleShape).background(Tonearm.bg).padding(1.5.dp),
            ) {
                Art(url, size - 3.dp, CircleShape)
            }
        }
    }
}

/**
 * A chart row's place before its art, as the desktop's numbered rows: the
 * number, and where the chart marks it, a green rise, a red fall or a grey
 * dot for no change, left of it.
 */
@Composable
fun Rank(rank: Int, trend: Trend, playing: Boolean) {
    val charted = trend != Trend.NONE
    Row(
        Modifier.width(if (charted) 46.dp else 28.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        if (charted) {
            Box(Modifier.width(14.dp).coming(remember { Laid() }), contentAlignment = Alignment.CenterStart) {
                when (trend) {
                    Trend.UP -> Canvas(Modifier.size(12.dp, 8.dp)) {
                        drawPath(Path().apply {
                            moveTo(size.width / 2, 0f); lineTo(size.width, size.height); lineTo(0f, size.height); close()
                        }, Color(0xFF3EC46D))
                    }
                    Trend.DOWN -> Canvas(Modifier.size(12.dp, 8.dp)) {
                        drawPath(Path().apply {
                            moveTo(0f, 0f); lineTo(size.width, 0f); lineTo(size.width / 2, size.height); close()
                        }, Color(0xFFFF4F5E))
                    }
                    else -> Box(Modifier.padding(start = 3.5.dp).size(5.dp).clip(CircleShape).background(Tonearm.faint))
                }
            }
        }
        val laid = remember { Laid(16.dp) }
        Text(
            rank.toString(), modifier = Modifier.weight(1f).coming(laid), onTextLayout = { laid.text = it }, color = if (playing) Tonearm.accent else Tonearm.dim,
            fontFamily = Tonearm.font, fontSize = 16.sp, textAlign = TextAlign.Center, maxLines = 1,
        )
    }
    Spacer(Modifier.width(12.dp))
}

/** A small badge before a song's artist: the "E" of an explicit one, or
 *  which version it is. */
@Composable
private fun SongBadge(text: String) {
    val room = if (text.length == 1) Modifier.width(14.dp) else Modifier.padding(horizontal = 4.dp)
    Box(
        Modifier.padding(end = 6.dp).height(14.dp).clip(Tonearm.tagShape).coming().background(Tonearm.faint).then(room),
        contentAlignment = Alignment.Center,
    ) {
        Text(text, color = Tonearm.bg, fontFamily = Tonearm.font, fontWeight = FontWeight.Bold, fontSize = 9.sp, lineHeight = 9.sp)
    }
}

// ----------------------------------------------------------------- cards

/**
 * A song in a column of four, as YouTube Music's "Song mixes": its art, its
 * title and artist, and a ⋮ at the end for its menu (a long press opens it
 * too).
 */
@Composable
fun GridRow(item: Item, playing: Boolean, onClick: () -> Unit, onMenu: () -> Unit) {
    Row(
        Modifier.comesIn()
            .fillMaxWidth()
            .combinedClickable(onClick = onClick, onLongClick = onMenu)
            .padding(start = 16.dp, top = 8.dp, bottom = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        // A video keeps its 16:9 shape at the same height (issue #10).
        PlayingArt(item.thumb, 56.dp, if (item.round()) CircleShape else Tonearm.artShape(56.dp),
            playing = playing && item.videoId != null, width = if (item.wide) 100.dp else 56.dp)
        Column(Modifier.weight(1f).padding(start = 14.dp)) {
            Title(item.title, color = if (playing) Tonearm.accent else Tonearm.text)
            Row(verticalAlignment = Alignment.CenterVertically) {
                ItemMarks(item)
                Dim(LocalSongLine.current?.invoke(item) ?: item.line())
            }
        }
        Box(
            Modifier.size(44.dp).clip(Tonearm.iconShape).clickable(onClick = onMenu),
            contentAlignment = Alignment.Center,
        ) {
            // The three dots stood upright, as YouTube Music's ⋮. Only the
            // filled icon font has them.
            Icon(Icons.dots, role = IconRole.Control, tone = IconTone.Idle, filled = true, modifier = Modifier.rotate(90f))
        }
    }
}

/**
 * A big square card, as YouTube Music's "Your daily discover": the art
 * fills it, the title and the line under it over a shade at its top. A
 * playlist or mix has an arrow after its title and plays from a button in
 * the corner; a song plays from a tap. A long press opens its menu.
 */
@Composable
fun FeatureCard(item: Item, size: Dp, actions: Actions) {
    val song = item.videoId != null
    Box(
        Modifier.comesIn().size(size).clip(Tonearm.panelShape).outlined(Tonearm.panelShape)
            .combinedClickable(onClick = { actions.tap(item) }, onLongClick = { actions.menu(item) }),
    ) {
        Picture(item.thumb.ifEmpty { null }, within = Modifier.background(Tonearm.raised))
        // The words stay readable over any art.
        Box(
            Modifier.fillMaxWidth().fillMaxHeight(0.5f)
                .background(Brush.verticalGradient(listOf(Color(0xB3000000), Color.Transparent))),
        )
        Column(Modifier.padding(horizontal = 20.dp, vertical = 18.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Title(item.title, size = 18.sp, weight = FontWeight.Bold, modifier = Modifier.weight(1f, fill = false))
                if (!song) Icon(Icons.right, role = IconRole.Small, modifier = Modifier.padding(start = 6.dp))
            }
            Spacer(Modifier.height(2.dp))
            Text(
                item.cardLine, bone = true, color = Color(0xD9FFFFFF), fontFamily = Tonearm.font, fontSize = 15.sp,
                maxLines = 2, overflow = TextOverflow.Ellipsis, lineHeight = 20.sp,
            )
        }
        // Why it was picked, in italics along the bottom, as YouTube
        // Music's app has it: "Sounds like Rendezvous by Don Toliver".
        if (item.because.isNotEmpty()) {
            Box(
                Modifier.align(Alignment.BottomStart).fillMaxWidth().fillMaxHeight(0.3f)
                    .background(Brush.verticalGradient(listOf(Color.Transparent, Color(0x99000000)))),
            )
            Text(
                item.because, color = Color.White, fontFamily = Tonearm.font, fontSize = 13.sp,
                fontStyle = androidx.compose.ui.text.font.FontStyle.Italic,
                maxLines = 1, overflow = TextOverflow.Ellipsis,
                modifier = Modifier.align(Alignment.BottomStart)
                    .padding(start = 20.dp, bottom = 18.dp, end = if (song) 20.dp else 76.dp),
            )
        }
        if (!song) {
            Box(
                Modifier.align(Alignment.BottomEnd).padding(14.dp).size(48.dp).clip(CircleShape).coming()
                    .background(Color(0xCC08080A)).clickable { actions.playItem(item) },
                contentAlignment = Alignment.Center,
            ) {
                Icon(Icons.play, role = IconRole.Control, filled = true)
            }
        }
    }
}

@Composable
fun ItemCard(item: Item, width: Dp, wide: Boolean, actions: Actions) {
    val shape = if (item.round()) CircleShape else Tonearm.tileShape
    val artHeight = if (wide) width * 9f / 16f else width
    Column(
        Modifier.comesIn().width(width).combinedClickable(
            // Tonearm Mixes' card while it makes the mixes has nothing to open yet.
            onClick = { if (item.browseId != DJ_MAKING) actions.tap(item) },
            // Its menu, on a long press, as the desktop's right click.
            onLongClick = { if (item.browseId != DJ_MAKING) actions.cardMenu(item) },
        ),
    ) {
        Box {
            Picture(item.thumb.ifEmpty { null }, Modifier.width(width).height(artHeight).clip(shape).outlined(shape), within = Modifier.background(Tonearm.raised))
            // Albums, playlists and mixes play from the card, as on desktop.
            if (item.videoId == null && !item.round() && item.browseId != DJ_MAKING) {
                Box(
                    Modifier
                        .align(Alignment.BottomEnd)
                        .padding(8.dp)
                        .size(36.dp)
                        .clip(CircleShape)
                        .coming()
                        .background(Color(0xCC08080A))
                        .clickable {
                            if (isPlayingList(item.browseId, item.playlistId)) actions.togglePlay() else actions.playItem(item)
                        },
                    contentAlignment = Alignment.Center,
                ) {
                    PlaySign(playFace(item.browseId, item.playlistId), IconTone.Art, IconRole.Small)
                }
            }
        }
        Spacer(Modifier.height(8.dp))
        // One line, cut short: a shelf is as tall as its tallest card on
        // screen, so a title wrapping to two would make it jump as that
        // card scrolled into view.
        // Tonearm Mixes' card while it makes today's mixes says what it is
        // up to, a line that changes every few seconds.
        val title = if (item.browseId == DJ_MAKING) {
            val line by produceState(item.title) {
                while (true) {
                    value = withContext(Dispatchers.IO) { runCatching { uniffi.tonearm_android.djMaking() }.getOrNull() } ?: value
                    kotlinx.coroutines.delay(1000)
                }
            }
            line
        } else item.title
        Title(title, size = 14.sp, lines = 1,
            modifier = if (item.round()) Modifier.fillMaxWidth() else Modifier)
        // A mixed playlist: the mark before its own line, as in rows, the
        // words "Mixed playlist" taking too much room on a card.
        Row(verticalAlignment = Alignment.CenterVertically) {
            if (item.mixed) MixedMark()
            Dim(item.cardLine, 13.sp, lines = 1)
        }
    }
}

/** The browse id of Tonearm Mixes' card while today's mixes are being made. */
const val DJ_MAKING = "tonearm:dj:making"
/** The card's subtitle while today's mixes are made (`dj::MAKING_SUBTITLE`); the
 *  strip otherwise. */
const val DJ_MAKING_NOW = "Making today's mixes"

/** Today's Tonearm Mixes row, once made while Home showed the card for them:
 *  swapped in where the card was. Home sets it; a Home showing the card
 *  again (a new day) clears it. */
object DjFresh {
    var done by mutableStateOf(false)
    var shelf by mutableStateOf<Shelf?>(null)
    /** Raised when another device starts making today's mixes: Home is
     *  fetched again, to show the card. */
    var round by mutableIntStateOf(0)
}

/** A row of cards across, as a Home shelf of cards. */
@Composable
internal fun CardRow(items: List<Item>, actions: Actions) {
    LazyRow(
        contentPadding = PaddingValues(horizontal = 16.dp),
        horizontalArrangement = Arrangement.spacedBy(14.dp),
    ) {
        items(items) { ItemCard(it, 150.dp, false, actions) }
    }
}

// ---------------------------------------------------------------- shelves

/** Four songs to a column, columns side by side, as YouTube Music's "Song
 *  mixes", "Quick picks" and an artist's top songs: each column nearly the
 *  screen's width, the next one peeking in, and a fling turning one column
 *  at a time, however hard, like pages. */
@Composable
fun SongPages(items: List<Item>, actions: Actions, onTap: (Item) -> Unit) {
    val pages = remember(items) { items.chunked(4) }
    var tallest by remember(items) { mutableIntStateOf(0) }
    // Not saved with the page: come back to on its last column, often a song
    // or two, the row looked as if the rest had gone.
    val state = remember(items) { PagerState { pages.size } }
    val peek = 40.dp
    val column = LocalConfiguration.current.screenWidthDp.dp - peek
    HorizontalPager(
        state = state,
        pageSize = PageSize.Fixed(column),
        // Room after the last column, so it too settles at the left edge
        // like the rest, not short of it with the one before still showing.
        contentPadding = PaddingValues(end = peek),
        verticalAlignment = Alignment.Top,
        flingBehavior = PagerDefaults.flingBehavior(state, pagerSnapDistance = PagerSnapDistance.atMost(1)),
        key = { it },
    ) { page ->
        // Every page as tall as the tallest seen (a full one of four), so
        // a last page of one doesn't shrink the row and pull up what's
        // under it as it scrolls in.
        Column(
            Modifier.width(column)
                .heightIn(min = with(LocalDensity.current) { tallest.toDp() })
                .onSizeChanged { if (it.height > tallest) tallest = it.height },
        ) {
            pages[page].forEach { item ->
                GridRow(
                    item,
                    playing = item.videoId != null && item.videoId == actions.playing,
                    onClick = { onTap(item) },
                    onMenu = { actions.menu(item) },
                )
            }
        }
    }
}

/** A section's heading: its title, then "Play all" (`onPlayAll`) and the
 *  arrow to everything in it (`onShowAll`) on the right. As on YouTube
 *  Music, a tap anywhere along the heading shows everything too, save on
 *  Play all, which keeps its own tap. The title keeps its look. */
@Composable
fun SectionHeader(title: String, onShowAll: (() -> Unit)?, onPlayAll: (() -> Unit)? = null) {
    Row(
        Modifier.comesIn().fillMaxWidth()
            .then(
                if (onShowAll != null) {
                    Modifier.clickable(
                        interactionSource = remember { MutableInteractionSource() },
                        indication = null,
                        onClick = onShowAll,
                    )
                } else Modifier,
            )
            .padding(start = 16.dp, end = 8.dp, top = 22.dp, bottom = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Title(title, size = 20.sp, weight = FontWeight.Bold, modifier = Modifier.weight(1f))
        // On the page's edge when there is no arrow after it.
        onPlayAll?.let { PillButton("Play all", small = true, modifier = Modifier.padding(end = if (onShowAll == null) 8.dp else 4.dp), onClick = it) }
        onShowAll?.let { ShowAllArrow(it) }
    }
}

/** A section's way to everything in it: an arrow on the right of its
 *  title, as YouTube Music's. */
@Composable
fun ShowAllArrow(onClick: () -> Unit) {
    Box(
        Modifier.size(40.dp).clip(Tonearm.iconShape).clickable(onClick = onClick).semantics { contentDescription = "Show all" },
        contentAlignment = Alignment.Center,
    ) { Icon(Icons.right, role = IconRole.Control) }
}

/** How many songs an artist's top songs show: four pages of four. */
private const val POPULAR_SONGS = 16

/** An artist's top songs, as YouTube Music's phone app has them: "Popular
 *  songs" with Play all and an arrow to the whole list, then four pages of
 *  four. The page comes with five; the rest are read from the list behind
 *  the arrow. Play all and a tap play the list from there. */
@Composable
fun PopularSongs(shelf: Shelf, actions: Actions) {
    val moreId = shelf.moreId
    var songs by remember(shelf.items) { mutableStateOf(shelf.items.filter { it.videoId != null || shelf.blank }) }
    // Asked again back online, when the longer list didn't come.
    LaunchedEffect(moreId, Connection.online) {
        val id = moreId ?: return@LaunchedEffect
        if (songs.size > shelf.items.size) return@LaunchedEffect
        val page = withContext(Dispatchers.IO) { actions.browse(id, shelf.moreParams) }
        val all = page?.shelves?.flatMap { it.items }?.filter { it.videoId != null }.orEmpty()
        // The page's own five keep their play counts, which the list may not have.
        val own = shelf.items.associateBy { it.videoId }
        if (all.size > songs.size) songs = all.map { own[it.videoId] ?: it }
    }
    Column {
        SectionHeader(
            POPULAR_TITLE,
            onShowAll = moreId?.let { id -> { actions.open(id, shelf.moreParams, POPULAR_TITLE) } },
            onPlayAll = if (songs.isNotEmpty()) ({ actions.playList(songs, 0, all = true) }) else null,
        )
        val shown = songs.take(POPULAR_SONGS)
        CompositionLocalProvider(LocalSongLine provides { it.topSongLine }) {
            SongPages(shown, actions) { item -> actions.playList(songs, songs.indexOf(item).coerceAtLeast(0)) }
        }
    }
}

fun LazyListScope.shelf(
    shelf: Shelf,
    actions: Actions,
    mixing: Boolean = false,
    /** How far mix mode is on, eased, as the rows open and close the room for
     *  their transitions; [mixing] until they are closed. */
    mixLevel: () -> Float = { 1f },
    /** By the pair they are for, as a song can be in a list twice. */
    mixRows: Map<Pair<String, String?>, MixRow> = emptyMap(),
    /** The song after the shelf's last, when the list runs on in another. */
    follows: String? = null,
    playlistId: String? = null,
    mixItems: Map<String, Item> = emptyMap(),
    /** The page's id, when it is a Spotify playlist. */
    spotifyId: String? = null,
    /** That playlist's songs in its own order, by which a row's song is
     *  played: the list shown can be sorted or searched. */
    spotifySongs: List<Item> = emptyList(),
    /** One of the user's own playlists: a song row swiped left asks to
     *  take it out. */
    onRemove: ((Item) -> Unit)? = null,
    /** On an artist's page, its top songs page across as YouTube Music's. */
    artist: Boolean = false,
    /** The page's only shelf: its cards wrap down the page. */
    wrap: Boolean = false,
    /** Whether its songs show who added them (`showsAdders`). */
    adders: Boolean = true,
) {
    // Tonearm Mixes making today's mixes: a card of its own across the page,
    // nothing to tap, above the mixes there were.
    val making = shelf.items.firstOrNull { it.browseId == DJ_MAKING }
    if (making != null) {
        if (shelf.title.isNotEmpty()) item(contentType = "title") { Bones(shelf.blank) { SectionHeader(shelf.title, onShowAll = null) } }
        val rest = shelf.items.filter { it.browseId != DJ_MAKING }
        // Once they're made, the card shrinks to its strip and the mixes
        // before fade out for today's, in this spot only: Home isn't
        // fetched again.
        item(contentType = "dj-making") {
            Bones(shelf.blank) { Column {
                Box(Modifier.comesIn()) { DjMakingCard(making.title, strip = making.subtitle != DJ_MAKING_NOW) }
                AnimatedContent(
                    targetState = DjFresh.done,
                    transitionSpec = {
                        fadeIn(tween(400, delayMillis = 320)) togetherWith fadeOut(tween(320)) using
                            androidx.compose.animation.SizeTransform(clip = false) { _, _ -> tween(400, delayMillis = 160) }
                    },
                    label = "dj-made",
                ) { done ->
                    val row = if (done) DjFresh.shelf?.items.orEmpty().filter { it.browseId != DJ_MAKING } else rest
                    if (row.isNotEmpty()) {
                        Column {
                            Spacer(Modifier.height(14.dp))
                            CardRow(row, actions)
                        }
                    } else Spacer(Modifier.height(1.dp))
                }
            } }
        }
        return
    }
    if (artist && shelf.title == "Popular" && shelf.layout == ShelfLayout.LIST) {
        item(contentType = "popular") { Bones(shelf.blank) { PopularSongs(shelf, actions) } }
        return
    }
    if (shelf.title.isNotEmpty()) {
        item(contentType = "title") {
            // Rows of songs to play, as "Song mixes": "Play all"
            // plays them in order, as YouTube Music's.
            val songs = shelf.items.filter { it.videoId != null || shelf.blank }
            Bones(shelf.blank) { SectionHeader(
                shelf.title,
                onShowAll = shelf.moreId?.let { id -> { actions.open(id, shelf.moreParams, shelf.title) } },
                onPlayAll = if (shelf.layout == ShelfLayout.GRID && songs.isNotEmpty()) ({ actions.playList(songs, 0, all = true) }) else null,
            ) }
        }
    }
    when (shelf.layout) {
        // Search's pick, as the desktop's: a card of its own.
        ShelfLayout.LIST if shelf.title == "Top result" && shelf.items.size == 1 -> item(contentType = "top") {
            val item = shelf.items[0]
            val playing = item.videoId != null && item.videoId == actions.playing
            Bones(shelf.blank) { TopResultCard(
                item,
                playing = playing,
                onClick = { if (item.videoId != null) actions.playList(shelf.items, 0) else actions.tap(item) },
                onPlay = { if (playing) actions.togglePlay() else actions.playItem(item) },
                onMenu = { actions.menu(item) },
                running = playing && actions.playingNow,
            ) }
        }
        ShelfLayout.LIST -> {
          // Any list with people on its songs (a collaborative playlist, a
          // Blend, a Taste match) is a playlist, laid out as one.
          val people = shelf.items.any { it.addedBy.isNotEmpty() }
          itemsIndexed(shelf.items, contentType = { _, _ -> "row" }) { i, item ->
            // In mix mode, the line from the transition above runs on over
            // this row's top margin to its cover: drawn over the row, as
            // the row's own background hides the line drawn above it.
            val prev = shelf.items.getOrNull(i - 1)?.videoId
            val joinAbove = mixing && item.videoId != null && prev != null && mixRows[prev to item.videoId] != null
            val join by animateFloatAsState(if (joinAbove) 1f else 0f, tween(MIX_ROW_MS), label = "join")
            Bones(shelf.blank) { Column(
                Modifier.drawWithContent {
                    drawContent()
                    val line = if (mixing) join * mixLevel() else 0f
                    if (line > 0f) {
                        val x = 41.dp.toPx()
                        drawLine(Color.White.copy(alpha = 0.2f * line), Offset(x, 0f), Offset(x, 7.dp.toPx()), 1.dp.toPx())
                    }
                },
            ) {
                val episode = item.episode
                if (episode != null) {
                    EpisodeRow(item, episode, actions) { actions.playList(shelf.items, i) }
                    return@Column
                }
                // A Spotify song not matched yet has no menu to offer.
                val viewOnly = item.videoId == null && item.browseId == null && item.playlistId == null
                // A song swipes right into the queue, and on the user's
                // own playlist left to come out of it.
                val song = item.videoId != null
                SwipeRow(
                    onQueue = if (song) ({ actions.addToQueue(item) }) else null,
                    onRemove = if (song && item.setVideoId != null) onRemove?.let { remove -> { remove(item) } } else null,
                ) {
                ItemRow(
                    item,
                    playing = item.videoId != null && item.videoId == actions.playing,
                    onClick = {
                        if (item.unreleased) {
                            actions.notify("${item.title} isn't out yet")
                        } else if (spotifyId != null && (playlistId == null || item.videoId == null)) {
                            actions.spotifyPlay(spotifyId, spotifySongs.indexOf(item), false)
                        } else if (item.videoId != null) {
                            if (playlistId != null) actions.playListFromPlaylist(shelf.items, i, playlistId)
                            else actions.playList(shelf.items, i)
                        } else actions.tap(item)
                    },
                    // A long press: its menu.
                    onPlay = if (viewOnly) null else ({ actions.menu(item) }),
                    rank = if (shelf.ranked) i + 1 else 0,
                    // A playlist's songs as Spotify lays them out, ⋮ and all.
                    onMenu = when {
                        playlistId == null && spotifyId == null && !people -> null
                        viewOnly -> ({ actions.notify("Still finding ${item.title} on YouTube Music") })
                        else -> ({ actions.menu(item) })
                    },
                    adders = adders,
                )
                }
                if (mixing && (shelf.blank || item.videoId != null)) {
                    val following = (i + 1..shelf.items.lastIndex).firstNotNullOfOrNull { shelf.items[it].videoId } ?: follows
                    MixRowLine(
                        mixRows[item.videoId to following],
                        starting = actions.mixStarting == item.videoId,
                        level = mixLevel,
                        onPreview = { row ->
                            row.toVideoId?.let { next ->
                                val from = mixItems[row.fromVideoId]
                                val to = mixItems[next]
                                if (from != null && to != null) {
                                    // The list plays on after the pair, as it does on the Windows build.
                                    val after = shelf.items.drop(i + 1).filter { it.videoId != null }.drop(1)
                                    actions.previewMix(from, to, after)
                                }
                            }
                        },
                    ) { row ->
                        row.toVideoId?.let { next ->
                            val from = mixItems[row.fromVideoId]
                            val to = mixItems[next]
                            if (from != null && to != null) actions.editMix(from, to)
                        }
                    }
                }
            } }
          }
        }
        // Pages to open and nothing to show for them, such as Explore's
        // "New releases", "Charts" and "Moods & genres": buttons, not
        // empty cards.
        // (A blank's cards have no art either, but a line under them.)
        ShelfLayout.CARDS if shelf.items.all { it.thumb.isEmpty() && it.videoId == null && !(shelf.blank && it.subtitle.isNotEmpty()) } -> item(contentType = "buttons") {
            Bones(shelf.blank) { LazyRow(
                contentPadding = PaddingValues(start = 16.dp, end = 16.dp, bottom = 4.dp),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                items(shelf.items) { item -> Chip(item.title) { actions.tap(item) } }
            } }
        }
        // Two a row (one for videos), down the page.
        // Songs in pages of four, on a page of their own: one long list.
        ShelfLayout.GRID if wrap -> items(shelf.items, contentType = { "row" }) { item ->
            ItemRow(
                item,
                playing = item.videoId != null && item.videoId == actions.playing,
                onClick = { if (item.videoId != null) actions.playList(shelf.items, shelf.items.indexOf(item)) else actions.tap(item) },
                onPlay = { actions.menu(item) },
            )
        }
        ShelfLayout.CARDS if wrap -> wrappedCards(shelf, actions)
        ShelfLayout.WIDE if wrap -> wrappedCards(shelf, actions)
        ShelfLayout.CARDS, ShelfLayout.WIDE -> item(contentType = "cards") {
            val wide = shelf.layout == ShelfLayout.WIDE
            Bones(shelf.blank) { LazyRow(
                contentPadding = PaddingValues(horizontal = 16.dp),
                horizontalArrangement = Arrangement.spacedBy(14.dp),
            ) {
                items(shelf.items) { ItemCard(it, if (wide) 260.dp else 150.dp, wide, actions) }
            } }
        }
        ShelfLayout.GRID -> item(contentType = "grid") {
            Bones(shelf.blank) { SongPages(shelf.items, actions) { actions.tap(it) } }
        }
        ShelfLayout.FEATURE -> item(contentType = "feature") {
            // Big cards one after the other, the next peeking in, as
            // YouTube Music's "Your daily discover": one card a flick, never
            // several at once on a hard one, as SongPages' columns.
            val state = rememberPagerState { shelf.items.size }
            val card = LocalConfiguration.current.screenWidthDp.dp - 56.dp
            Bones(shelf.blank) { HorizontalPager(
                state = state,
                pageSize = PageSize.Fixed(card),
                // Room after the last card, so it settles at the left too.
                contentPadding = PaddingValues(start = 16.dp, end = 40.dp),
                pageSpacing = 12.dp,
                verticalAlignment = Alignment.Top,
                flingBehavior = PagerDefaults.flingBehavior(state, pagerSnapDistance = PagerSnapDistance.atMost(1)),
            ) { page -> FeatureCard(shelf.items[page], card, actions) } }
        }
    }
}

/** A page's only row of cards, as "Show all" opens, wrapped down the page:
 *  two a row, or one for videos. */
private fun LazyListScope.wrappedCards(shelf: Shelf, actions: Actions) {
    val wide = shelf.layout == ShelfLayout.WIDE
    val across = if (wide) 1 else 2
    items(shelf.items.chunked(across), contentType = { "card-row" }) { row ->
        val width = (LocalConfiguration.current.screenWidthDp.dp - 32.dp - 14.dp * (across - 1)) / across
        Row(
            Modifier.padding(horizontal = 16.dp).padding(bottom = 18.dp),
            horizontalArrangement = Arrangement.spacedBy(14.dp),
        ) {
            row.forEach { ItemCard(it, width, wide, actions) }
        }
    }
}

// ----------------------------------------------------------------- header

/** Where a page header's title and play button are on screen (root
 *  pixels), told by `PageHeader`, for `PinnedBar` to pin them at the top
 *  once they scroll up under it. */
class PinnedHeader {
    var title by mutableStateOf("")
    var titleBottom by mutableFloatStateOf(Float.POSITIVE_INFINITY)
    var playTop by mutableFloatStateOf(Float.POSITIVE_INFINITY)
    var playLeft by mutableFloatStateOf(0f)
    var playSize by mutableFloatStateOf(0f)
    var play by mutableStateOf<(() -> Unit)?>(null)
    /** The buttons at the top right, and what a tap on one does. */
    var corners by mutableStateOf(emptySet<Corner>())
    var onCorner: (Corner) -> Unit = {}
    /** The order picked is still being worked out: Sort by spins. */
    var sorting by mutableStateOf(false)
    /** The one of those tapped while the page loads, once that is a while:
     *  it spins. */
    var waiting by mutableStateOf<Corner?>(null)
    /** Whether the page is saved, as its Save button has it now, for the
     *  menu to offer the right way. */
    var saved by mutableStateOf<Boolean?>(null)
    /** The same for an artist's Follow button. */
    var followed by mutableStateOf<Boolean?>(null)
    var mixed by mutableStateOf(false)
    /** The page's ids, for the play button's sign (`playFace`). */
    var ids by mutableStateOf(emptyList<String?>())
    /** The bar's bottom edge, once it is laid out. */
    var barBottom by mutableFloatStateOf(0f)
    /** The play button's place in the bar. */
    var slotTop by mutableFloatStateOf(0f)
    var slotLeft by mutableFloatStateOf(0f)
    var slotSize by mutableFloatStateOf(0f)
    /** The play button has reached the bar and is on its way into it (or
     *  there): the bar draws it, and the page's own is hidden. */
    val playPinned: Boolean get() = play != null && barBottom > 0f && slotSize > 0f && playTop < barBottom

    /** The title and play button start in the bar, as past the header. */
    fun startInBar() {
        titleBottom = Float.NEGATIVE_INFINITY
        playTop = Float.NEGATIVE_INFINITY
        // Where the last page's bar was, or its first frame has neither.
        barBottom = place[0]
        slotTop = place[1]
        slotLeft = place[2]
        slotSize = place[3]
    }

    fun keepPlace() {
        place = floatArrayOf(barBottom, slotTop, slotLeft, slotSize)
    }

    /** 1 to 0 over the last [fade] pixels before the play button reaches
     *  the bar and takes those buttons' place. */
    private fun left(fade: Float): Float = when {
        play == null || barBottom <= 0f -> 1f
        playPinned -> 0f
        else -> ((playTop - barBottom) / fade).coerceIn(0f, 1f)
    }

    /** How far the buttons show: they are gone in the first half of that… */
    fun cornersShown(fade: Float): Float = (left(fade) * 2 - 1).coerceAtLeast(0f)

    /** …and the title, which would run under them, comes in the second. */
    fun titleRoom(fade: Float): Float =
        if (play == null || corners.isEmpty()) 1f else (1 - left(fade) * 2).coerceAtLeast(0f)

    private companion object {
        var place = FloatArray(4)
    }
}

/** A page's bar at the top, as Spotify's: clear over the art, the page
 *  fading out under it as the title scrolls up to it (`fadeUnder`); then the title slides up into it, on the
 *  back button's line, and the play button, reaching it, slides up into
 *  its right end over the next 64dp of scrolling (and back out the same way). It takes no touches but the button's. */
@Composable
fun PinnedBar(pin: PinnedHeader) {
    val density = LocalDensity.current
    val fade = with(density) { 48.dp.toPx() }
    val slide = with(density) { 28.dp.toPx() }
    val travel = with(density) { 64.dp.toPx() }
    // How far the button is on its way from the page into the bar: 0 as
    // its top touches the bar, 1 once it is there. Gone from the list, it
    // is all the way.
    val flight by remember {
        derivedStateOf { if (!pin.playPinned) 0f else ((pin.barBottom - pin.playTop) / travel).coerceIn(0f, 1f) }
    }
    var origin by remember { mutableStateOf(Offset.Zero) }
    Box(Modifier.fillMaxSize().onGloballyPositioned { c -> origin = c.positionInRoot() }) {
        PinnedBarStrip(pin, fade, slide)
        val play = pin.play
        if (play != null) {
            // One disc, the page's size, moved and scaled from where the
            // page's button is toward the bar's place for it, so it reads
            // as the same button travelling, never a second one.
            // Always there, and only shown or hidden while drawing, in the
            // same frame the page's own hides or shows: put in only once
            // it was needed, it came a frame late, and for that frame
            // there was no button at all.
            Box(
                Modifier.size(PLAY).graphicsLayer {
                    if (!pin.playPinned) {
                        // Out of sight, and out of reach of any tap.
                        alpha = 0f
                        translationY = -100_000f
                        return@graphicsLayer
                    }
                    alpha = 1f
                    val t = FastOutSlowInEasing.transform(flight)
                    val from = if (pin.playSize > 0f) pin.playSize else size.width
                    val top = if (pin.playTop.isFinite()) pin.playTop else pin.slotTop
                    val left = if (pin.playTop.isFinite()) pin.playLeft else pin.slotLeft
                    val scale = (from + (pin.slotSize - from) * t) / size.width
                    transformOrigin = TransformOrigin(0f, 0f)
                    scaleX = scale
                    scaleY = scale
                    translationX = left + (pin.slotLeft - left) * t - origin.x
                    translationY = top + (pin.slotTop - top) * t - origin.y
                },
            ) {
                PlayDisc(mixed = pin.mixed, face = playFace(*pin.ids.toTypedArray()), onClick = play)
            }
        }
        // There since before the page came.
        Stayed(true) { CornerButtons(pin, fade) }
    }
}

/**
 * A list page's search, a screen over the page laid out as Search's: the
 * box pinned at the top, taking the keyboard, and the page's songs fading
 * under it, in the page's sort, leaving out those missing any word typed
 * (in the title, artists or album, as the desktop's search in the page).
 * Back, or the arrow beside the box, closes it. `rows` draws the songs
 * left as the page draws its own, with `actions` that put the keyboard away.
 */
@Composable
private fun FindScreen(
    songs: Shelf,
    hint: String,
    actions: Actions,
    rows: LazyListScope.(Shelf, Actions) -> Unit,
    onClose: () -> Unit,
) {
    var find by remember { mutableStateOf("") }
    val keyboard = androidx.compose.ui.platform.LocalSoftwareKeyboardController.current
    // Each song's words in lowercase, read once.
    val words = remember(songs) { songs.items.map { "${it.title} ${it.subtitle} ${it.album}".lowercase() } }
    val found = remember(songs, find) {
        val wanted = find.lowercase().split(' ').filter { it.isNotBlank() }
        if (wanted.isEmpty()) songs
        else songs.copy(items = songs.items.filterIndexed { i, _ -> wanted.all { it in words[i] } })
    }
    val back = rememberBackSwipe()
    BackSwipeHandler(back, onBack = onClose)
    val list = rememberLazyListState()
    Box(
        Modifier.sinksWith(back).fillMaxSize().background(Tonearm.bg)
            // Nothing under it takes a touch.
            .clickable(interactionSource = null, indication = null) {},
    ) {
        PinnedHeaderPage("find", list, header = {
            // Back, centred on the box beside it.
            Row(Modifier.padding(start = 8.dp), verticalAlignment = Alignment.CenterVertically) {
                CornerIcon(Icons.left, null, onClose)
                Box(Modifier.weight(1f)) {
                    SearchBox(find, { find = it }, onFocus = {}, hint = hint, focus = true, onSearch = { keyboard?.hide() })
                }
            }
        }) {
            val focus = androidx.compose.ui.platform.LocalFocusManager.current
            val tapped = remember(actions) { actions.puttingAway { keyboard?.hide(); focus.clearFocus() } }
            Box(Modifier.fillMaxSize()) {
                LazyColumn(
                    Modifier.fillMaxSize(),
                    state = list,
                    contentPadding = PaddingValues(bottom = 24.dp + LocalUnderPlayer.current),
                ) {
                    item(contentType = "top") { PinnedSpace() }
                    rows(found, tapped)
                }
                if (found.items.isEmpty()) NoResults("No songs for “${find.trim()}”", "Check the spelling, or try other words.")
            }
        }
    }
}

/** Said in the middle of a page when a search finds nothing: what was
 *  searched for, then what to try. */
@Composable
fun BoxScope.NoResults(title: String, line: String) {
    Column(
        Modifier.align(Alignment.Center).padding(horizontal = 32.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        Text(
            title, color = Tonearm.text, fontFamily = Tonearm.font, fontSize = 20.sp,
            fontWeight = FontWeight.Bold, textAlign = TextAlign.Center,
        )
        Spacer(Modifier.height(8.dp))
        Text(line, color = Tonearm.dim, fontFamily = Tonearm.font, fontSize = 14.sp, textAlign = TextAlign.Center)
    }
}

/** The user's own playlists, kept on the phone so that one of their pages
 *  shows its pen while it loads. Filled when the app starts, and by the
 *  page of one made since; ids without "VL". */
object OwnPlaylists {
    private const val PREFS = "own_playlists"
    private const val KEY = "ids"
    private var prefs: android.content.SharedPreferences? = null
    private val ids = androidx.compose.runtime.mutableStateSetOf<String>()

    fun has(pageId: String) = pageId.removePrefix("VL") in ids

    fun load(context: android.content.Context) {
        if (prefs != null) return
        val p = context.getSharedPreferences(PREFS, android.content.Context.MODE_PRIVATE)
        prefs = p
        ids.addAll(p.getStringSet(KEY, emptySet()).orEmpty())
    }

    /** The whole list, as the account now has it: playlists gone are dropped. */
    fun replace(list: Collection<String>) {
        val fresh = list.map { it.removePrefix("VL") }.toSet()
        if (fresh == ids.toSet()) return
        ids.retainAll(fresh)
        ids.addAll(fresh)
        save()
    }

    fun add(playlistId: String) {
        if (ids.add(playlistId.removePrefix("VL"))) save()
    }

    private fun save() {
        prefs?.edit()?.putStringSet(KEY, ids.toSet())?.apply()
    }
}

/** How tall the tabs and the mini-player (when there is one) floating over
 *  the bottom of the main pages are, 0 away from them: each page's list ends that much further down, so its
 *  last items scroll clear of it. */
val LocalUnderPlayer = androidx.compose.runtime.compositionLocalOf { 0.dp }

/** A page's big play button: what it plays. `sorted`, the songs play in
 *  the order they are shown in, not the list's own. */
fun pagePlay(header: Header, songs: List<Item>, pageId: String?, actions: Actions, sorted: Boolean = false): (() -> Unit)? {
    val spotify = pageId?.takeIf { it.startsWith("spotify:") }
    // YouTube Music's own mix is picked anew each time it is asked for, so
    // the songs shown play, not another pick of them. Its made playlists
    // (RDCLAK…) stay as they are.
    val picked = header.playlistId?.let { it.startsWith("RD") && !it.startsWith("RDCLAK") } == true
    val ordered = (spotify ?: header.playlistId)?.takeIf { (sorted || header.mixLocked || picked) && songs.isNotEmpty() }
    val start: () -> Unit = when {
        // A Tonearm mix is Tonearm's own, not a YouTube Music
        // playlist: its songs, in the order they mix.
        ordered != null -> { { actions.playListFromPlaylist(songs, 0, ordered, all = true) } }
        spotify != null -> { { actions.spotifyPlay(spotify, null, false) } }
        header.shuffle != null && header.banner -> { { actions.playWatch(header.shuffle!!) } }
        header.playlistId != null -> { { actions.playItem(playlistItem(header.playlistId!!, header.title)) } }
        songs.isNotEmpty() -> { { actions.playList(songs, 0, all = true) } }
        else -> return null
    }
    return { if (isPlayingList(pageId, header.playlistId)) actions.togglePlay() else start() }
}

/** The line between a sheet's parts: under its title, and over its buttons
 *  where a list scrolls between the two. */
@Composable
fun SheetLine(modifier: Modifier = Modifier) {
    Box(modifier.fillMaxWidth().height(1.dp).background(Tonearm.line))
}

/** A sheet's grab bar: 36 by 4, round at the ends. The one every sheet
 *  shows, so they all look alike. */
@Composable
fun GrabBar(modifier: Modifier = Modifier, color: Color = Tonearm.line) {
    Box(modifier.size(width = 36.dp, height = 4.dp).clip(Tonearm.barShape).background(color))
}

/** What every button in a page's top corners sits on, alone or grouped:
 *  40dp high, 8dp in from the edge under the status bar, see-through dark,
 *  in the app's button shape. The one place their look is set, so the back
 *  button and the group across from it can't drift apart. */
private fun Modifier.cornerSurface(clear: Boolean = false) =
    statusBarsPadding().padding(8.dp).height(40.dp).clip(Tonearm.iconShape).background(if (clear) Color.Transparent else Color(0x9908080A))

/** One icon in a top corner's surface, 40dp square. `says` names it for a
 *  screen reader, where the icon has no name of its own. */
@Composable
private fun CornerIcon(glyph: String, says: String?, onClick: () -> Unit, filled: Boolean = false, busy: Boolean = false) {
    Box(Modifier.size(40.dp).clickable(onClick = onClick).semantics { says?.let { contentDescription = it } }, contentAlignment = Alignment.Center) {
        if (busy) CircularProgressIndicator(color = Tonearm.text, strokeWidth = 2.dp, modifier = Modifier.size(IconRole.Nav.size * 0.8f))
        else Icon(glyph, role = IconRole.Nav, filled = filled)
    }
}

/** A page's button in a top corner, such as back. [clear]: no surface, over
 *  a slim header's colour, which the surface would show against. */
@Composable
fun CornerButton(glyph: String, onClick: () -> Unit, modifier: Modifier = Modifier, clear: Boolean = false) {
    Box(modifier.cornerSurface(clear)) { CornerIcon(glyph, null, onClick) }
}

/** The buttons a page can have at the top right, in their order there. */
enum class Corner(val glyph: String, val says: String?) {
    /** The list's search (`FindScreen`). */
    SEARCH(Icons.search, "Search in this list"),
    SORT(Icons.viewList, "Sort by"),
    /** Edit playlist, on the user's own. */
    EDIT(Icons.edit, "Edit playlist"),
    /** An artist's links to other sites, once they are found. */
    LINKS(Icons.globe, "Links"),
    MENU(Icons.dots, null),
}

/** The ones a page has, the same while it loads as once it is here. A
 *  Spotify page has no menu. */
private fun cornersOf(pageId: String?, banner: Boolean, own: Boolean, links: Boolean = false): Set<Corner> = buildSet {
    if (!banner) { add(Corner.SEARCH); add(Corner.SORT) }
    if (own && !banner) add(Corner.EDIT)
    if (links) add(Corner.LINKS)
    if (pageId?.startsWith("spotify:") != true) add(Corner.MENU)
}

/** The page's buttons at the top right, grouped in one pill of the back
 *  button's look: the list's search and Sort by, Edit playlist's pen on the
 *  user's own playlist, an artist's links, then the page's menu at the end.
 *  The links come after the page: the pill grows to its left for them, so
 *  the menu stays where it is. They make way for
 *  the play button (`PinnedHeader.cornersShown`), and come back the same way. */
@Composable
private fun BoxScope.CornerButtons(pin: PinnedHeader, fade: Float) {
    val shown by remember { derivedStateOf { pin.cornersShown(fade) } }
    // Faded all the way, they are out of reach too.
    if (shown > 0.02f) {
        Row(
            Modifier.align(Alignment.TopEnd).graphicsLayer { alpha = shown }.cornerSurface(),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Corner.entries.forEach { corner ->
                val button = @Composable {
                    CornerIcon(corner.glyph, corner.says, { pin.onCorner(corner) }, filled = corner == Corner.MENU,
                        busy = pin.waiting == corner || corner == Corner.SORT && pin.sorting)
                }
                if (corner == Corner.LINKS) {
                    AnimatedVisibility(corner in pin.corners, enter = fadeIn() + expandHorizontally(), exit = fadeOut() + shrinkHorizontally()) { button() }
                } else if (corner in pin.corners) button()
            }
        }
    }
}

@Composable
private fun PinnedBarStrip(pin: PinnedHeader, fade: Float, slide: Float) {
    // …and the small title comes up over the next 28dp, once the big one
    // is under it and the corner's buttons are out of its way.
    val rise by remember {
        derivedStateOf {
            minOf(((pin.barBottom - pin.titleBottom) / slide).coerceIn(0f, 1f), pin.titleRoom(fade))
        }
    }
    val play = pin.play
    val laid = remember { Laid() }
    Box(
        Modifier.fillMaxWidth()
            .graphicsLayer { alpha = if (pin.barBottom > 0f) 1f else 0f }
            .onGloballyPositioned { c ->
                pin.barBottom = c.positionInRoot().y + c.size.height
                pin.keepPlace()
            },
    ) {
        Row(
            Modifier.statusBarsPadding().height(BAR).padding(start = 60.dp, end = if (play != null) 22.dp else 16.dp + 40.dp * pin.corners.size),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(
                pin.title, color = Tonearm.text, fontFamily = Tonearm.font, fontSize = 18.sp,
                fontWeight = FontWeight.Bold, maxLines = 1, overflow = TextOverflow.Ellipsis,
                onTextLayout = { laid.text = it },
                modifier = Modifier.weight(1f).graphicsLayer {
                    alpha = rise
                    translationY = (1f - rise) * 12.dp.toPx()
                }.coming(laid),
            )
            if (play != null) {
                Spacer(Modifier.width(12.dp))
                // The button's place: it is drawn travelling, over the bar.
                Box(
                    Modifier.size(PLAY).onGloballyPositioned { c ->
                        val at = c.positionInRoot()
                        pin.slotTop = at.y
                        pin.slotLeft = at.x
                        pin.slotSize = c.size.width.toFloat()
                        pin.keepPlace()
                    },
                )
            }
        }
    }
}

@Composable
fun PageHeader(
    header: Header,
    songs: List<Item>,
    actions: Actions,
    canMix: Boolean = false,
    mixing: Boolean? = false,
    onMixToggle: (Boolean) -> Unit = {},
    /** The page's id and params, as it was opened. */
    pageId: String? = null,
    pageParams: String? = null,
    /** Told where the title and play button are, for `PinnedBar`. */
    pin: PinnedHeader? = null,
    /** What the play button does; no button without it. */
    play: (() -> Unit)? = null,
) {
    // The bar over the page is its header: title and play button, never
    // moving. Under it only the row of actions, which scrolls away.
    val slim = isSlim(pageId) && pin != null
    if (pin != null) {
        // Scrolled out of the list: both are above the top.
        DisposableEffect(pin) {
            onDispose {
                pin.titleBottom = Float.NEGATIVE_INFINITY
                pin.playTop = Float.NEGATIVE_INFINITY
            }
        }
    }
    Column(Modifier.fillMaxWidth()) {
        // Every page's art fills the top, up under the status bar, fading
        // into the page with the title over it: an artist's wide banner,
        // or an album or playlist's square cover, whole.
        // An album's moving cover or an artist's moving picture, where Apple
        // Music has one and Settings allows it, plays over the still once
        // its first frame is drawn.
        val moves = (header.banner || header.label in ALBUM_LABELS) && !LocalBones.current
        var motion by remember(header.title, header.byline) { mutableStateOf<String?>(null) }
        if (moves) {
            LaunchedEffect(header.title, header.byline) {
                motion = withContext(Dispatchers.IO) {
                    runCatching {
                        if (header.banner) actions.artistMotion(pageId.orEmpty(), header.title, songs.take(5))
                        else actions.albumMotion(header.title, header.byline, songs.firstOrNull()?.title ?: "")
                    }.getOrNull()
                }
            }
        }
        val title: @Composable BoxScope.() -> Unit = {
            Column(Modifier.align(Alignment.BottomStart).padding(horizontal = 16.dp)) {
                header.dj?.let { DjEyebrow(it.eyebrow, Modifier.padding(bottom = 6.dp)) }
                Title(header.title, size = if (header.banner) 40.sp else 32.sp, weight = FontWeight.ExtraBold, lines = 2,
                    modifier = Modifier.onGloballyPositioned { c -> pin?.titleBottom = c.positionInRoot().y + c.size.height })
            }
        }
        val dj = header.dj
        if (slim) {
            Spacer(Modifier.statusBarsPadding().height(BAR))
        } else if (dj != null) {
            DjHeaderArt(dj, header.thumb, actions, title)
        } else {
            HeaderArt(header.thumb, header.banner, motion, title)
        }
        // Who a playlist is by may come with their picture, and its details
        // can be long: both keep one height, so nothing moves as they come.
        val playlist = !header.banner && header.label !in ALBUM_LABELS
        if (!slim) Column(Modifier.padding(horizontal = 16.dp, vertical = 6.dp)) {
            // A collaborative playlist: its members' avatars where the
            // owner's name goes, opening Collaborate, as YouTube Music's.
            val members = header.members
            val collabId = header.playlistId
            if (members.isNotEmpty() && collabId != null) {
                MemberStack(members) { actions.collaborate(collabId, header.title) }
            } else if (header.listeners.isNotEmpty()) {
                // A Spotify Blend or a Taste match: who it's for, their
                // faces, then the byline, as Spotify has them.
                Row(verticalAlignment = Alignment.CenterVertically) {
                    AvatarStack(header.listeners, size = FACE, most = 5)
                    if (header.byline.isNotEmpty()) {
                        Title(header.byline, size = 15.sp, weight = FontWeight.Medium, modifier = Modifier.padding(start = 8.dp))
                    }
                }
            } else if (header.byline.isNotEmpty()) {
                Title(
                    header.byline, size = 15.sp, weight = FontWeight.Medium,
                    modifier = (if (playlist) Modifier.heightIn(min = FACE).wrapContentHeight() else Modifier).clickable(enabled = header.bylineId != null) {
                        header.bylineId?.let { actions.open(it, null, header.byline) }
                    },
                )
            }
            // An artist's page says so by itself.
            val meta = listOf(header.label.takeIf { it != "Artist" }.orEmpty(), header.meta).filter { it.isNotEmpty() }.joinToString(" • ")
            if (meta.isNotEmpty()) Dim(meta, 13.sp, lines = if (playlist) 1 else 2, modifier = Modifier.padding(top = 2.dp))
            // A release not out yet counts down to its day, ticking, as
            // Apple Music's pre-release pages do.
            header.releaseAt?.let { Countdown(it) }
        }
        // The desktop's row: the big round play button, then icons alone.
        // An artist's play button plays their shuffle, as YouTube Music's.
        // A Spotify playlist's play and shuffle match what they need, so
        // they are there before any song is matched.
        val spotify = pageId?.takeIf { it.startsWith("spotify:") }
        val shuffle: (() -> Unit)? = when {
            spotify != null -> { { actions.spotifyPlay(spotify, null, true) } }
            header.banner -> null
            header.shuffle != null -> { { actions.playWatch(header.shuffle!!) } }
            header.playlistId != null && songs.size > 1 -> {
                { actions.playListFromPlaylist(songs.shuffled(), 0, header.playlistId!!, all = true) }
            }
            songs.size > 1 -> { { actions.playList(songs.shuffled(), 0, all = true) } }
            else -> null
        }
        // Spotify's arrangement with our own buttons: the page's small
        // actions on the left (save or follow, then its menu, which also
        // has an artist's radio), shuffle and the big round play button at
        // the right end, under the thumb. Save and follow flip at once.
        var saved by remember(header, Undone.count) { mutableStateOf(header.saved) }
        var followed by remember(header, Undone.count) { mutableStateOf(header.followed) }
        Row(
            Modifier.fillMaxWidth().padding(start = 4.dp, end = if (slim) 4.dp else 16.dp, top = 8.dp, bottom = 6.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            // These take the room the others leave, and the download's pill
            // what is left of that, so it never pushes a button out.
            Row(Modifier.weight(1f), verticalAlignment = Alignment.CenterVertically) {
                val channel = header.channelId
                val following = followed
                if (header.banner && channel != null && following != null) {
                    PillButton(
                        if (following) "Following" else "Follow",
                        modifier = Modifier.padding(start = 12.dp, end = 4.dp),
                    ) { followed = !following; actions.follow(channel, !following, header.title) }
                }
                val playlist = header.playlistId
                val isSaved = saved
                if (!header.banner && playlist != null && isSaved != null) {
                    SaveButton(isSaved) {
                        saved = !isSaved
                        actions.setSaved(playlist, !isSaved, header.title)
                    }
                }
                // Download, after save, as Spotify has it: an album's or
                // playlist's songs, kept up to date from then on.
                // Once it is, a tap offers to delete them again; with some
                // missing and none on their way, it fetches those.
                if (!header.banner && spotify == null && LocalBones.current) HeroIcon(Icons.download) {}
                else if (!header.banner && spotify == null) {
                    val downloads = LocalDownloads.current
                    var removing by remember { mutableStateOf(false) }
                    val kept = pageId?.takeIf { it in downloads.lists }
                    HeaderDownload(pageId, songs, Modifier.weight(1f, fill = false)) { step ->
                        when {
                            step == DownloadStep.SAVED || step == DownloadStep.COMING && kept != null -> removing = true
                            pageId != null -> actions.downloadCollection(header.asItem(saved, pageId, pageParams))
                            else -> actions.download(songs)
                        }
                    }
                    if (removing) {
                        val count = songs.count { downloads.isSaved(it.videoId) }
                        ConfirmDialog(
                            title = "Remove downloads?",
                            text = if (kept != null) "${header.title} will no longer be saved on this phone. Songs you downloaded by themselves stay."
                            else "${if (count == 1) "1 song" else "$count songs"} from ${header.title} will be deleted from this phone.",
                            confirm = "Remove",
                            onDismiss = { removing = false },
                        ) {
                            removing = false
                            if (kept != null) actions.removeDownloadList(kept) else actions.removeDownloads(songs.mapNotNull { it.videoId })
                        }
                    }
                }
                // A Spotify playlist has only play and shuffle: its menu is
                // for YouTube Music's.
                if (pin != null) SideEffect { pin.saved = saved; pin.followed = followed }
                // The page's menu is at the top right (`CornerButtons`).
                if (spotify == null && (pin == null || slim)) HeroIcon(Icons.dots, filled = true) {
                    val item = header.asItem(saved, pageId, pageParams)
                    when {
                        header.banner -> actions.pageMenu(item, followed == true)
                        // The user's own playlist: Edit playlist is the pen at
                        // the top right, not in here.
                        else -> actions.menu(item)
                    }
                }
            }
            // The play button is where these are on other pages (`CornerButtons`).
            if (slim) {
                HeroIcon(Icons.search) { pin.onCorner(Corner.SEARCH) }
                HeroIcon(Icons.viewList, tone = if (pin.sorting) IconTone.On else IconTone.Idle) { pin.onCorner(Corner.SORT) }
            }
            shuffle?.let { HeroIcon(Icons.shuffle, onClick = it) }
            // A Tonearm mix always mixes: no button to turn it off.
            if (canMix && !header.mixLocked) {
                if (mixing == null) {
                    Bone(Modifier.padding((48.dp - IconRole.Page.size) / 2).size(IconRole.Page.size), Tonearm.iconShape)
                } else {
                    MixButton(mixing || header.mixLocked) { if (!header.mixLocked) onMixToggle(!mixing) }
                }
            }
            play?.takeIf { !slim }?.let {
                Spacer(Modifier.width(8.dp))
                Box(
                    Modifier
                        .onGloballyPositioned { c ->
                            pin?.let {
                                val at = c.positionInRoot()
                                it.playTop = at.y
                                it.playLeft = at.x
                                it.playSize = c.size.width.toFloat()
                            }
                        }
                        // Gone once it is pinned in the bar, not seen twice.
                        .graphicsLayer { alpha = if (pin?.playPinned == true) 0f else 1f },
                ) {
                    PlayDisc(mixed = mixing == true, face = playFace(pageId, header.playlistId), onClick = it)
                }
            }
        }
        header.likedPage?.let { LikedByRow(header, it, actions) }
    }
}

/** Opens the list of an artist's links to other sites; null until they are
 *  found, and for an artist with none. */
@Composable
private fun artistLinksOpener(channel: String?, onFailed: (String) -> Unit): (() -> Unit)? {
    var links by remember(channel) { mutableStateOf(emptyList<uniffi.tonearm_android.ArtistLink>()) }
    LaunchedEffect(channel) {
        if (channel != null) links = withContext(Dispatchers.IO) { runCatching { uniffi.tonearm_android.artistLinks(channel) }.getOrDefault(emptyList()) }
    }
    val context = LocalContext.current
    return remember(links) {
        if (links.isEmpty()) null
        else ({
            val marks = links.withIndex().associate { (i, link) -> i to siteIcon(link.site) }
            Choices.open = ChoiceRequest("Links", links.map { it.name }, null, marks) { i ->
                val link = links[i]
                runCatching { context.startActivity(android.content.Intent(android.content.Intent.ACTION_VIEW, android.net.Uri.parse(link.url))) }
                    .onFailure { onFailed("Couldn't open ${link.name}") }
            }
        })
    }
}

private fun siteIcon(site: uniffi.tonearm_android.ArtistSite) = when (site) {
    uniffi.tonearm_android.ArtistSite.WEBSITE -> Icons.globe
    uniffi.tonearm_android.ArtistSite.INSTAGRAM -> Icons.instagram
    uniffi.tonearm_android.ArtistSite.TIK_TOK -> Icons.tiktok
    uniffi.tonearm_android.ArtistSite.X -> Icons.xLogo
    uniffi.tonearm_android.ArtistSite.FACEBOOK -> Icons.facebook
    uniffi.tonearm_android.ArtistSite.YOU_TUBE -> Icons.youtube
    uniffi.tonearm_android.ArtistSite.SOUND_CLOUD -> Icons.soundcloud
    uniffi.tonearm_android.ArtistSite.SPOTIFY -> Icons.spotify
    uniffi.tonearm_android.ArtistSite.APPLE_MUSIC -> Icons.appleMusic
}

/** On an artist's page, the way to the listener's liked songs by them: the
 *  artist's picture with a heart on it, how many there are, and an arrow.
 *  Not there when there are none. */
@Composable
private fun LikedByRow(header: Header, page: String, actions: Actions) {
    var count by remember(page) { mutableStateOf(header.likedCount) }
    LaunchedEffect(page) {
        withContext(Dispatchers.IO) { actions.likedCount(page) }?.let { count = it }
    }
    if (count == 0u) return
    val open = { actions.open(page, null, "Liked songs") }
    Row(
        Modifier.fillMaxWidth()
            .clickable(onClick = open)
            .padding(start = 16.dp, end = 8.dp, top = 12.dp, bottom = 4.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Box {
            Art(uniffi.tonearm_android.artAt(header.thumb, 160u), 56.dp, CircleShape)
            Box(
                Modifier.align(Alignment.BottomEnd).offset(x = 4.dp, y = 2.dp).size(24.dp)
                    .clip(CircleShape).background(Tonearm.bg),
                contentAlignment = Alignment.Center,
            ) { Icon(Icons.heart, role = IconRole.Mark, filled = true, tone = IconTone.On) }
        }
        Column(Modifier.weight(1f).padding(start = 14.dp)) {
            Title("Liked songs")
            Dim("${if (count == 1u) "1 song" else "$count songs"} • ${header.title}")
        }
        // The headings' own arrow, in line with the one right under it.
        ShowAllArrow(open)
    }
}

/** How big the faces under a page's title are. */
private val FACE = 28.dp

/** A collaborative playlist's members under its title: their avatars,
 *  overlapping, then a "•••" bubble, as YouTube Music has them. */
@Composable
fun MemberStack(avatars: List<String>, onClick: () -> Unit) {
    Row(
        Modifier.clip(Tonearm.barShape).clickable(onClick = onClick),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        avatars.take(5).forEachIndexed { index, url ->
            Box(
                Modifier.offset(x = (-8 * index).dp).size(FACE).clip(CircleShape).background(Tonearm.bg).padding(1.5.dp),
            ) {
                Art(url, 25.dp, CircleShape)
            }
        }
        val shift = (-8 * avatars.take(5).size).dp
        Box(
            Modifier.offset(x = shift).size(FACE).clip(CircleShape).background(Tonearm.bg).padding(1.5.dp)
                .clip(CircleShape).background(Tonearm.raised),
            contentAlignment = Alignment.Center,
        ) {
            Text("•••", color = Tonearm.text, fontFamily = Tonearm.font, fontSize = 9.sp, maxLines = 1)
        }
    }
}

/** An icon on its own in the row under a page's title, as the desktop's
 *  `HeroIcon`: soft white, 28 tall, in a 48dp touch target. */
/** Add to playlist's mark in a 48 dp button, as the desktop's `SaveButton`:
 *  a plus in a ring, or a tick in a filled circle once saved, with a small
 *  bounce when pressed. Now playing's opens Add to playlist; a page's saves
 *  it to the library straight away. */
@Composable
fun SaveButton(saved: Boolean, onClick: () -> Unit) {
    val scale = remember { androidx.compose.animation.core.Animatable(1f) }
    var pressed by remember { mutableIntStateOf(0) }
    LaunchedEffect(pressed) {
        if (pressed > 0) {
            scale.snapTo(0.8f)
            scale.animateTo(1f, androidx.compose.animation.core.spring(dampingRatio = 0.4f, stiffness = 600f))
        }
    }
    Box(
        Modifier.size(48.dp).clip(Tonearm.iconShape).clickable {
            pressed++
            onClick()
        },
        contentAlignment = Alignment.Center,
    ) {
        Box(Modifier.graphicsLayer { scaleX = scale.value; scaleY = scale.value }) {
            SaveCircle(saved, IconRole.Page, tone = IconTone.Idle)
        }
    }
}

@Composable
fun HeroIcon(glyph: String, filled: Boolean = false, tone: IconTone = IconTone.Idle, onClick: () -> Unit) {
    Box(
        Modifier.size(48.dp).clip(Tonearm.iconShape).clickable(onClick = onClick),
        contentAlignment = Alignment.Center,
    ) {
        Icon(glyph, role = IconRole.Page, filled = filled, tone = tone)
    }
}

/** A [PillButton]'s height. */
private val BUTTON = 36.dp

@Composable
private fun MixButton(mixing: Boolean, onClick: () -> Unit) {
    Box(
        Modifier.size(48.dp).clip(Tonearm.iconShape).clickable(
            interactionSource = remember { androidx.compose.foundation.interaction.MutableInteractionSource() },
            indication = null,
            onClick = onClick,
        ),
        contentAlignment = Alignment.Center,
    ) {
        Box(Modifier.coming(corner = ICON_BONE)) {
            MixedMark(Modifier.semantics { contentDescription = if (mixing) "Mix mode on" else "Mix mode off" }, IconRole.Page, tone = if (mixing) IconTone.On else IconTone.Idle, sliders = true)
        }
    }
}

@Composable
private fun MixRowLine(row: MixRow?, starting: Boolean, level: () -> Float, onPreview: (MixRow) -> Unit, onEdit: (MixRow) -> Unit) {
    // Between the two songs' covers, as the desktop's list: a line from one
    // cover down to the next with the transition's chip on it under the
    // covers, and the song's tempo and key at the right.
    // Its bones fade into it once it has come.
    val came by animateFloatAsState(if (row != null) 1f else 0f, tween(MIX_ROW_MS), label = "mix row")
    Box(
        Modifier.fillMaxWidth()
            // The room for it opens and closes with mix mode. It shows only
            // once there is room for the chip, so it is never over a cover.
            .layout { measurable, constraints ->
                val whole = MIX_ROW.roundToPx()
                val placed = measurable.measure(constraints.copy(minHeight = whole, maxHeight = whole))
                val height = (whole * level()).roundToInt()
                layout(placed.width, height) {
                    placed.placeWithLayer(0, (height - whole) / 2) {
                        alpha = ((level() - 0.4f) / 0.6f).coerceIn(0f, 1f)
                        // Or the line would be cut at the room's edges while it fades.
                        compositingStrategy = CompositingStrategy.ModulateAlpha
                    }
                }
            }
            // Down the middle of the covers (16 in, 50 wide), and on over the
            // rows' own 7 dp margins, cover to cover.
            .drawBehind {
                if (row?.toVideoId == null) return@drawBehind
                val hidden = MIX_ROW.toPx() * (1f - level()) / 2
                drawRect(
                    Color.White.copy(alpha = 0.2f * came), Offset(40.5.dp.toPx(), hidden - 7.dp.toPx()),
                    Size(1.dp.toPx(), size.height - 2 * hidden + 7.dp.toPx()),
                )
            },
    ) {
        if (came < 1f) {
            Row(
                Modifier.fillMaxSize().graphicsLayer { alpha = 1f - came }.padding(horizontal = 16.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Bone(Modifier.width(84.dp).height(28.dp), Tonearm.iconShape)
                Spacer(Modifier.weight(1f))
                Bone(Modifier.width(48.dp).height(12.dp))
                Spacer(Modifier.width(10.dp))
                Bone(Modifier.width(26.dp).height(12.dp))
            }
        }
        if (row != null) {
            // It fades in whole, so nothing in it does so again.
            Stayed(true) {
                Row(
                    Modifier.fillMaxSize().graphicsLayer { alpha = came }.padding(horizontal = 16.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    if (row.toVideoId != null) MixChip(row, starting, onPreview, onEdit)
                    Spacer(Modifier.weight(1f))
                    // From what is being worked out to the tempo and key.
                    AnimatedContent(
                        row,
                        transitionSpec = { fadeIn(tween(MIX_ROW_MS)).togetherWith(fadeOut(tween(MIX_ROW_MS))).using(null) },
                        contentAlignment = Alignment.CenterEnd,
                        contentKey = { it.analysisState },
                        label = "analysis",
                    ) { MixRowEnd(it) }
                }
            }
        }
    }
}

/** How long mix mode takes to turn on or off: the rows, Play and the button. */
private const val MIX_MS = 300
/** The room between two songs in mix mode. */
private val MIX_ROW = 36.dp
private const val MIX_ROW_MS = 220

/** Plays the transition, and opens it to be edited. */
@Composable
private fun MixChip(row: MixRow, starting: Boolean, onPreview: (MixRow) -> Unit, onEdit: (MixRow) -> Unit) {
    // Plays the transition, the chip's height so the two line up.
    Box(
        Modifier.size(28.dp).clip(Tonearm.iconShape)
            .background(Color(0xFF26262C))
            .border(1.dp, Color(0x14FFFFFF), Tonearm.iconShape)
            .clickable { onPreview(row) },
        contentAlignment = Alignment.Center,
    ) {
        if (starting) {
            CircularProgressIndicator(color = Tonearm.text, strokeWidth = 1.5.dp, modifier = Modifier.size(13.dp))
        } else {
            Icon(Icons.play, role = IconRole.Mark, filled = true, tone = IconTone.Strong)
        }
    }
    Spacer(Modifier.width(6.dp))
    Row(
        Modifier.height(28.dp).clip(Tonearm.iconShape)
            .background(Color(0xFF26262C))
            .border(1.dp, Color(0x14FFFFFF), Tonearm.iconShape)
            .clickable(
                interactionSource = remember { androidx.compose.foundation.interaction.MutableInteractionSource() },
                indication = null,
            ) { onEdit(row) }
            .padding(start = 10.dp, end = 12.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        if (row.transition == "Auto") Icon(Icons.mix, role = IconRole.Mark, tone = IconTone.On)
        else WaveMark(Tonearm.text)
        Spacer(Modifier.width(6.dp))
        Title(row.transition, size = 13.sp, weight = FontWeight.SemiBold, color = Tonearm.text)
        // A mix the correction library has for the pair: a bullet,
        // then the seal and its word in the accent.
        if (row.verified) {
            Bullet(13.sp)
            // A step up from the mark before the label, which fills
            // its size, as the seal's glyph does not.
            Icon(Icons.sealCheck, role = IconRole.Small, filled = true, tone = IconTone.On)
            Spacer(Modifier.width(6.dp))
            Title("Verified", size = 13.sp, weight = FontWeight.SemiBold, color = Tonearm.accent)
        }
    }
}

/** The song's tempo and key, or why there are none yet. */
@Composable
private fun MixRowEnd(row: MixRow) {
    Row(verticalAlignment = Alignment.CenterVertically) {
        if (row.analysisState.toInt() != 0) {
            // No tempo or key yet: say why, as the desktop's playlist does.
            // The words and the bar take the same room whichever shows, so
            // the row doesn't move as the analysis goes on.
            when (val state = row.analysisState.toInt()) {
                Analysis.WORKING, Analysis.FETCHING ->
                    AnalysisPill(fetching = state == Analysis.FETCHING, fraction = row.analysisFraction)
                else -> Box(Modifier.width(100.dp)) {
                    Dim(if (state == Analysis.QUEUED) "Queued" else "After a play", 12.sp, lines = 1)
                }
            }
        } else {
            if (row.bpm.isNotEmpty()) Dim("${row.bpm} BPM", 12.sp)
            Spacer(Modifier.width(10.dp))
            if (row.key.isNotEmpty()) {
                KeyChip(row.key, row.keyColor)
            } else Spacer(Modifier.width(26.dp))
        }
    }
}

/** A word or two in a small filled chip. */
@Composable
fun Tag(text: String, fill: Color, modifier: Modifier = Modifier) {
    Box(modifier.clip(Tonearm.tagShape).background(fill).padding(horizontal = 5.dp, vertical = 1.dp)) {
        Title(text, size = 11.sp, color = Color(0xFF101014), weight = FontWeight.Bold)
    }
}

/** A [Tag] whose words change while it shows: it grows or shrinks to the new
 *  ones as they take the old ones' place. */
@Composable
fun LiveTag(text: String, fill: Color, modifier: Modifier = Modifier) {
    AnimatedContent(
        text,
        modifier.clip(Tonearm.tagShape).background(fill),
        transitionSpec = {
            fadeIn(tween(160, delayMillis = 120)).togetherWith(fadeOut(tween(120)))
                .using(SizeTransform(clip = true) { _, _ -> tween(280) })
        },
        label = "tag",
    ) { Tag(it, Color.Transparent) }
}

/** A song's key on the Camelot wheel, as its coloured chip: a playlist's
 *  rows, the queue and the mix editor draw it from here. */
@Composable
fun KeyChip(key: String, color: UInt) = Tag(key, Color(color.toInt()))

val ALBUM_LABELS = setOf("Album", "EP", "Single")

/** The page itself as an item, for its menu: the same lines a long press
 *  on its card gives. `saved` is the page's save state as it is now. */
fun Header.asItem(saved: Boolean?, pageId: String? = null, pageParams: String? = null): Item = Item(
    kind = when {
        banner -> ItemKind.ARTIST
        label in ALBUM_LABELS -> ItemKind.ALBUM
        else -> ItemKind.PLAYLIST
    },
    title = title, subtitle = listOf(label, byline).filter { it.isNotEmpty() }.joinToString(" • ").ifEmpty { meta },
    thumb = thumb, duration = "", videoId = null,
    // The page's own id, so the menu can pin it to Quick access.
    browseId = if (banner) channelId else pageId, playlistId = playlistId, params = if (banner) null else pageParams,
    artist = byline, album = "", explicit = false,
    artists = if (!banner && byline.isNotEmpty()) listOf(Link(byline, bylineId)) else emptyList(),
    albumId = null, libraryPlaylist = if (saved != null) playlistId else null, saved = saved == true,
    color = null, trend = Trend.NONE,
)

/** How a page header's art is shaped: an artist's banner is wider than tall.
 *  On a screen on its side it is wider still, so the title and the buttons
 *  under it are on the screen too. */
@Composable
fun headerRatio(banner: Boolean): Float {
    val screen = LocalConfiguration.current
    return maxOf(if (banner) 1.25f else 1f, screen.screenWidthDp / (screen.screenHeightDp * 0.6f))
}

/** From clear at [from] of the way down to all [color] at the foot, eased at
 *  both ends: a straight fade shows a line where it starts and stops. */
private fun meltInto(color: Color, from: Float): Brush {
    val steps = 16
    return Brush.verticalGradient(
        *Array(steps + 1) { i ->
            val t = i / steps.toFloat()
            (from + (1f - from) * t) to color.copy(alpha = t * t * (3f - 2f * t))
        },
    )
}

/**
 * The top of every page with art: `art` across the full width, from the top
 * edge, fading into the page from part way down, with `over` on top (the
 * title, at the bottom). Pulled down past its top, the page moves and the
 * art stays where it is.
 */
@Composable
private fun HeaderTop(banner: Boolean, art: @Composable BoxScope.() -> Unit, over: @Composable BoxScope.() -> Unit) {
    Box(Modifier.fillMaxWidth().aspectRatio(headerRatio(banner))) {
        Box(Modifier.fillMaxSize().staysPut()) {
            art()
            // A square cover keeps more of itself clear before the fade.
            Box(Modifier.fillMaxSize().background(remember(banner) { meltInto(Tonearm.bg, if (banner) 0.15f else 0.3f) }))
        }
        over()
    }
}

/** A page's picture as its top; a bone sweeps there until it arrives. */
@Composable
fun HeaderArt(url: String, banner: Boolean, motion: String? = null, over: @Composable BoxScope.() -> Unit = {}) {
    HeaderTop(banner, art = {
        Picture(url.ifEmpty { null })
        // The moving cover, faded in over the still once it draws.
        motion?.let { MotionCover(it, Modifier.fillMaxSize()) }
    }, over)
}

/**
 * A Tonearm mix's art (docs/tonearm-dj.md, "The cover: strips"): its
 * three strips side by side over the scene's deep colour, each drifting up
 * and down without ever pausing, all the same way at the same pace, each a
 * beat behind the one before (7 s each way, 1.6 s apart, started part way
 * so it looks already running), the number big at the top right. Still
 * when Settings keeps pages still or the phone asks for less motion.
 * Before the strips are drawn, the still cover.
 */
@Composable
fun DjHeaderArt(dj: DjHeader, still: String, actions: Actions, over: @Composable BoxScope.() -> Unit = {}) {
    if (dj.strips.size < 3) {
        HeaderArt(still, false, null, over)
        return
    }
    val context = LocalContext.current
    val moving = remember(Prefs.version) {
        val scale = android.provider.Settings.Global.getFloat(
            context.contentResolver, android.provider.Settings.Global.ANIMATOR_DURATION_SCALE, 1f,
        )
        scale > 0f && runCatching { actions.movingPages() }.getOrDefault(true)
    }
    val deep = remember(dj.deep) {
        runCatching { Color(android.graphics.Color.parseColor(dj.deep)) }.getOrDefault(Tonearm.bg)
    }
    // Seconds into the 14 s loop, the same clock for all three strips.
    val clock = if (moving && LocalPageInSight.current) {
        rememberInfiniteTransition(label = "dj strips")
            .animateFloat(0f, 14f, infiniteRepeatable(tween(14_000, easing = LinearEasing)), label = "t").value
    } else 0f
    val ease = remember { androidx.compose.animation.core.CubicBezierEasing(0.45f, 0.05f, 0.55f, 0.95f) }
    HeaderTop(banner = false, art = { BoxWithConstraints(Modifier.fillMaxSize().background(deep)) {
        val side = maxWidth
        val gap = side * (6f / 640f)
        Row(Modifier.fillMaxSize(), horizontalArrangement = Arrangement.spacedBy(gap)) {
            dj.strips.take(3).forEachIndexed { n, strip ->
                // Where this strip is in its swing, -1 top to 1 bottom.
                val swing = if (moving) {
                    val phase = ((clock + 3.2f - 1.6f * n) % 14f + 14f) % 14f
                    val e = if (phase < 7f) ease.transform(phase / 7f) else ease.transform(1f - (phase - 7f) / 7f)
                    -1f + 2f * e
                } else 0f
                Box(Modifier.weight(1f).fillMaxHeight().clipToBounds()) {
                    Picture(
                        strip,
                        Modifier
                            .fillMaxWidth()
                            .requiredHeight(side * 1.15f)
                            .align(Alignment.Center)
                            .graphicsLayer { translationY = swing * 0.07f * size.height / 1.15f },
                    )
                }
            }
        }
        // The number, under the top bar's menu button.
        Text(
            dj.number,
            color = Color.White,
            fontSize = if (dj.number == "Radio") 44.sp else 76.sp,
            fontWeight = FontWeight.ExtraBold,
            letterSpacing = (-2).sp,
            fontFamily = Tonearm.font,
            modifier = Modifier.align(Alignment.TopEnd).statusBarsPadding().padding(top = 60.dp, end = 16.dp),
        )
    } }, over)
}

/** The line above a Tonearm mix's title: the Tonearm bars, then
 *  "TONEARM MIX • BEDROOM POP" in small spaced capitals. */
@Composable
fun DjEyebrow(text: String, modifier: Modifier = Modifier) {
    Row(modifier, verticalAlignment = Alignment.CenterVertically) {
        androidx.compose.foundation.Image(
            painterResource(R.drawable.logo_bars),
            contentDescription = null,
            modifier = Modifier.size(13.dp, 12.dp),
        )
        Text(
            text,
            color = Color.White.copy(alpha = 0.85f),
            fontSize = 11.sp,
            fontWeight = FontWeight.Bold,
            letterSpacing = 1.6.sp,
            fontFamily = Tonearm.font,
            modifier = Modifier.padding(start = 7.dp),
        )
    }
}

fun playlistItem(playlistId: String, title: String) = Item(
    kind = ItemKind.PLAYLIST, title = title, subtitle = "", thumb = "", duration = "",
    videoId = null, browseId = null, playlistId = playlistId, params = null,
    artist = "", album = "", explicit = false, artists = emptyList(), albumId = null,
    libraryPlaylist = null, saved = false, color = null, trend = Trend.NONE,
)

/**
 * Search's top result, as the desktop's: a raised card lit by its own
 * cover, blurred, with the cover large, the title large under nothing
 * else, what kind of thing it is, and a play button.
 */
/** Whether the song playing is playing rather than paused, for the bars
 *  over its art in lists and the queue. Set by the app as it changes. */
object PlayState {
    var running by mutableStateOf(false)
    /** The song playing is being opened, not heard yet. */
    var loading by mutableStateOf(false)
    /** The card or page the queue playing came from (`PlayingFrom.key`):
     *  its play button pauses rather than starting it over. */
    var from by mutableStateOf("")
    /** The card or page just asked to play, until it is heard: its play
     *  button spins meanwhile. */
    var starting by mutableStateOf("")
}

/** A card's or page's id as `PlayingFrom.key` keeps it: without "VL". */
fun listKey(id: String?): String = id?.removePrefix("VL").orEmpty()

/** Whether the queue playing came from the card or page with these ids. */
fun isPlayingList(vararg ids: String?): Boolean =
    PlayState.from.isNotEmpty() && ids.any { listKey(it) == PlayState.from }

/** The sign on a card's or page's play button (`PlaySign`): spinning while
 *  it starts, pause while its list plays, otherwise play. */
fun playFace(vararg ids: String?): Int = when {
    PlayState.starting.isNotEmpty() && ids.any { listKey(it) == PlayState.starting } -> 1
    PlayState.loading && isPlayingList(*ids) -> 1
    PlayState.running && isPlayingList(*ids) -> 3
    else -> 0
}

/**
 * Every play button's sign, as the desktop's `PlayFace`: 0 play, 1 a
 * spinner while what it plays starts, 3 pause while it plays. Each change
 * grows and fades in.
 */
@Composable
fun PlaySign(face: Int, tone: IconTone, role: IconRole = IconRole.Control) {
    androidx.compose.animation.AnimatedContent(
        face,
        transitionSpec = {
            (androidx.compose.animation.fadeIn(tween(150)) + androidx.compose.animation.scaleIn(tween(150), 0.6f))
                .togetherWith(androidx.compose.animation.fadeOut(tween(100)))
        },
        label = "play sign",
    ) { f ->
        Box(Modifier.size(role.size), contentAlignment = Alignment.Center) {
            when (f) {
                1 -> CircularProgressIndicator(color = tone.color, strokeWidth = 2.dp, modifier = Modifier.size(role.size * 0.8f))
                3 -> Icon(Icons.pause, role = role, filled = true, tone = tone)
                else -> Icon(Icons.play, role = role, filled = true, tone = tone)
            }
        }
    }
}

/** The mark of a playlist with mix mode on, as the desktop's `MixedMark`
 *  and Spotify's: a rounded square with two mixer sliders cut out, the
 *  left knob low, the right one high. Grey before a row's line; the page's
 *  Mix button draws the two sliders alone, bigger, lit while on. */
@Composable
fun MixedMark(
    modifier: Modifier = Modifier.padding(end = 5.dp),
    role: IconRole = IconRole.Mark,
    tone: IconTone = IconTone.Idle,
    /** The two sliders alone, with no square: the page's Mix button. */
    sliders: Boolean = false,
) {
    val mark = remember(sliders) {
        androidx.compose.ui.graphics.vector.PathParser()
            .parsePathString(if (sliders) Shapes.mix else Shapes.mixed)
            .toPath()
            .apply { fillType = androidx.compose.ui.graphics.PathFillType.EvenOdd }
    }
    val box = if (sliders) Shapes.mixBox else Shapes.mixedBox
    val color by androidx.compose.animation.animateColorAsState(tone.color, tween(MIX_MS), label = "mix mark")
    Canvas(modifier.size(role.size)) {
        scale(size.width / box, pivot = Offset.Zero) { drawPath(mark, color) }
    }
}

/** A row's art, with the playing song's moving bars over it (still while
 *  paused) on a dark wash, as YouTube Music marks the song playing. It spins
 *  until the song is heard. */
@Composable
fun PlayingArt(url: String, size: Dp, shape: Shape, playing: Boolean, width: Dp = size) {
    Box(contentAlignment = Alignment.Center) {
        Art(url, size, shape, width = width)
        if (playing) {
            Box(Modifier.size(width, size).clip(shape).background(Color(0x99000000)))
            if (PlayState.loading) CircularProgressIndicator(color = Color.White, strokeWidth = 2.dp, modifier = Modifier.size(20.dp))
            else PlayingBars(PlayState.running, Color.White, height = 16.dp)
        }
    }
}

/** The bars' movement, from the core: the desktop's own. */
private val barsLook by lazy { uniffi.tonearm_android.playingBars() }

/**
 * Four bars swelling and sinking one after another while the song plays,
 * settling at rest while it is paused, as the desktop's `Bars`.
 */
@Composable
fun PlayingBars(playing: Boolean, color: Color = Color.White, height: Dp = 16.dp) {
    val running = playing && LocalPageInSight.current
    val going = animateFloatAsState(if (running) 1f else 0f, tween(200), label = "bars going")
    val look = barsLook
    // Held where they are, not at the loop's start, as they settle.
    val at = remember { mutableFloatStateOf(0f) }
    if (running) LaunchedEffect(Unit) {
        val since = withFrameMillis { it } - (at.floatValue * look.loopMs.toInt()).toLong()
        while (true) withFrameMillis { at.floatValue = ((it - since) % look.loopMs.toLong()) / look.loopMs.toFloat() }
    }
    // Read only as it draws, so a step lays nothing out again.
    Canvas(Modifier.size(15.dp, height)) {
        val bar = 3.dp.toPx()
        val place = at.floatValue * look.steps.size
        val step = place.toInt() % look.steps.size
        val (now, next) = look.steps[step] to look.steps[(step + 1) % look.steps.size]
        repeat(4) { i ->
            val moving = now[i] + (next[i] - now[i]) * (place - place.toInt())
            val tall = size.height * (look.resting[i] + (moving - look.resting[i]) * going.value)
            drawRoundRect(color, Offset(i * 4.dp.toPx(), size.height - tall), Size(bar, tall), CornerRadius(1.dp.toPx()))
        }
    }
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
fun TopResultCard(
    item: Item, playing: Boolean, onClick: () -> Unit, onPlay: () -> Unit, onMenu: () -> Unit,
    /** It is the song playing and not paused: its button's bars move. */
    running: Boolean = false,
) {
    val shape = Tonearm.panelShape
    Box(
        Modifier.padding(horizontal = 16.dp, vertical = 4.dp).fillMaxWidth()
            .clip(shape).background(Tonearm.raised)
            .combinedClickable(onClick = onClick, onLongClick = onMenu),
    ) {
        // The cover, blurred and dimmed, as a wash behind the card.
        if (item.thumb.isNotEmpty()) {
            Picture(item.thumb.ifEmpty { null }, Modifier.matchParentSize().blur(40.dp).graphicsLayer { alpha = 0.55f })
            Box(
                Modifier.matchParentSize().background(
                    Brush.horizontalGradient(0f to Color(0x66000000), 1f to Color(0xB3000000)),
                ),
            )
        }
        // A song row's size, cover and words, so a long title still fits:
        // the card's wash and play button are what mark it as the top one.
        Row(Modifier.padding(12.dp), verticalAlignment = Alignment.CenterVertically) {
            Art(
                item.thumb, 56.dp,
                if (item.round()) CircleShape else Tonearm.artShape(56.dp),
                width = if (item.wide) 100.dp else 56.dp,
            )
            Column(Modifier.weight(1f).padding(start = 14.dp)) {
                Title(item.title, color = if (playing) Tonearm.accent else Tonearm.text)
                Row(Modifier.padding(top = 2.dp), verticalAlignment = Alignment.CenterVertically) {
                    ItemMarks(item)
                    Dim(item.line())
                }
            }
            if (playing) {
                // What is playing shows its bars, as the desktop's play
                // buttons do, and pauses or plays on from here.
                Box(
                    Modifier.padding(start = 10.dp).size(48.dp).clip(CircleShape)
                        .background(Tonearm.accent).clickable(onClick = onPlay),
                    contentAlignment = Alignment.Center,
                ) {
                    PlayingBars(running)
                }
            } else if (item.videoId != null || item.playlistId != null || item.browseId != null || LocalBones.current) {
                Box(Modifier.padding(start = 10.dp)) {
                    RoundButton(Icons.play, accent = true, size = 48.dp, onClick = onPlay)
                }
            }
        }
    }
}

@Composable
fun RoundButton(glyph: String, accent: Boolean = false, size: Dp = 52.dp, onClick: () -> Unit) {
    Box(
        Modifier.size(size).clip(CircleShape).coming()
            .background(if (accent) Tonearm.accent else Tonearm.text)
            .clickable(onClick = onClick),
        contentAlignment = Alignment.Center,
    ) {
        Icon(glyph, role = IconRole.Control, filled = true, tone = IconTone.Dark)
    }
}

/** The play button at the top of a page and in the bar it goes up into. */
private val PLAY = 44.dp

/** How tall that bar is, under the status bar. */
private val BAR = 56.dp

/** Whether a page has only the bar for its header (`PageHeader.slim`), as
 *  the listener's liked songs by an artist. */
private fun isSlim(pageId: String?) = pageId?.startsWith("tonearm:liked-by:") == true

/** The colour behind a slim header, from its [cover], fading out under the
 *  first songs. It stays put with the header. */
@Composable
private fun SlimGround(cover: String) {
    val context = androidx.compose.ui.platform.LocalContext.current
    var tint by remember { mutableStateOf<Color?>(null) }
    LaunchedEffect(cover) { if (cover.isNotEmpty()) coverTint(context, cover)?.let { tint = it } }
    val ground by androidx.compose.animation.animateColorAsState(tint ?: Color.Transparent, tween(400), label = "slim")
    Spacer(
        Modifier.fillMaxWidth()
            .background(Brush.verticalGradient(listOf(ground.copy(alpha = ground.alpha * 0.78f), ground.copy(alpha = 0f))))
            .statusBarsPadding().height(BAR + 104.dp),
    )
}

/**
 * The round play button at the top of a page, as the desktop's `PlayDisc`:
 * usually a solid disc in the accent colour; in mix mode a brushed metal
 * disc in a glowing accent ring, parted from it by a thin dark line and a
 * silver rim. The two fade into each other as mix mode turns on or off.
 */
@Composable
fun PlayDisc(mixed: Boolean, size: Dp = PLAY, face: Int = 0, onClick: () -> Unit) {
    val level by animateFloatAsState(if (mixed) 1f else 0f, tween(MIX_MS, easing = FastOutSlowInEasing), label = "mix")
    Box(Modifier.size(size).coming(corner = size / 2), contentAlignment = Alignment.Center) {
        if (level < 0.99f) {
            Box(
                Modifier.size(size)
                    .graphicsLayer { compositingStrategy = CompositingStrategy.ModulateAlpha; alpha = 1f - level }
                    .clip(CircleShape).background(Tonearm.accent).clickable(onClick = onClick),
                contentAlignment = Alignment.Center,
            ) {
                // The Windows build's share of the disc.
                PlaySign(face, IconTone.Dark, IconRole.Secondary)
            }
        }
        if (level > 0.01f) {
            Box(
                Modifier.size(size).graphicsLayer { compositingStrategy = CompositingStrategy.ModulateAlpha; alpha = level }
                    .drawBehind {
                        // The glow round the ring.
                        drawCircle(
                            Brush.radialGradient(
                                0.6f to Tonearm.accent.copy(alpha = 0.6f),
                                1f to Color.Transparent,
                                center = center, radius = this.size.minDimension * 0.5f + 11.dp.toPx(),
                            ),
                            radius = this.size.minDimension * 0.5f + 11.dp.toPx(),
                        )
                    }
                    .clip(CircleShape)
                    .clickable(onClick = onClick)
                    .drawBehind {
                        val r = this.size.minDimension / 2
                        drawCircle(Tonearm.accent, r)
                        drawCircle(Color(0xFF141414), r - 3.dp.toPx())
                        // Conic gradients start at the top, as the desktop's.
                        rotate(-90f) {
                            drawCircle(
                                Brush.sweepGradient(
                                    0f to Color(0xFF8E8E94), 45f / 360 to Color(0xFFC9C9CE),
                                    90f / 360 to Color(0xFF6A6A70), 140f / 360 to Color(0xFFE6E6EA),
                                    200f / 360 to Color(0xFF8A8A90), 270f / 360 to Color(0xFF5C5C62),
                                    315f / 360 to Color(0xFFD8D8DC), 1f to Color(0xFF8E8E94),
                                ),
                                r - 4.dp.toPx(),
                            )
                            // Brushed metal: light bands on the diagonal,
                            // dark across the middle.
                            drawCircle(
                                Brush.sweepGradient(
                                    0f to Color(0xFF4A464C), 30f / 360 to Color(0xFF5E5A60),
                                    80f / 360 to Color(0xFF2A272B), 95f / 360 to Color(0xFF1D1B1E),
                                    125f / 360 to Color(0xFF6A666C), 140f / 360 to Color(0xFFA6A3A8),
                                    170f / 360 to Color(0xFF5A565C), 220f / 360 to Color(0xFF3E3A40),
                                    265f / 360 to Color(0xFF2A272B), 275f / 360 to Color(0xFF1D1B1E),
                                    305f / 360 to Color(0xFF6A666C), 320f / 360 to Color(0xFFA6A3A8),
                                    345f / 360 to Color(0xFF5A565C), 1f to Color(0xFF4A464C),
                                ),
                                r - 6.dp.toPx(),
                            )
                        }
                    },
                contentAlignment = Alignment.Center,
            ) {
                PlaySign(face, IconTone.Art, IconRole.Secondary)
            }
        }
    }
}

/** Whether a list has been scrolled down from its top, for `StatusBar`.
 *  Read from the first item and its offset, which are state, so what
 *  reads it follows the scroll. */
fun androidx.compose.foundation.lazy.LazyListState.scrolledDown(): Boolean =
    firstVisibleItemIndex > 0 || firstVisibleItemScrollOffset > 0

/**
 * The page fading out as it goes under a bar fixed over its top, rather
 * than the bar filling in with a colour that cuts it off: nothing of it
 * above `edge`, then more and more of it over `fade`, all of it below. By
 * `amount`: 0 leaves the page whole (at its top), 1 is the full fade. What
 * is behind the page (Home's sky) keeps showing. Home's
 * and Library's header (`PinnedHeaderPage`) and the list pages' bar
 * (`PinnedBar`) both use it. Both read while drawing, so it keeps up with
 * any fling.
 */
fun Modifier.fadeUnder(edge: () -> Float, amount: () -> Float, fade: Dp = 28.dp): Modifier = this
    .graphicsLayer { compositingStrategy = androidx.compose.ui.graphics.CompositingStrategy.Offscreen }
    .drawWithContent {
        drawContent()
        val s = amount().coerceIn(0f, 1f)
        if (s <= 0f) return@drawWithContent
        val top = edge().coerceAtLeast(0f)
        val end = top + fade.toPx()
        drawRect(
            androidx.compose.ui.graphics.Brush.verticalGradient(
                0f to Color.Black.copy(alpha = 1f - s),
                top / end to Color.Black.copy(alpha = 1f - s),
                1f to Color.Black,
                startY = 0f, endY = end,
            ),
            blendMode = androidx.compose.ui.graphics.BlendMode.DstIn,
        )
    }

/** How tall the pinned header over a page is, for `PinnedSpace`. */
val LocalPinnedHeight = androidx.compose.runtime.compositionLocalOf { 0.dp }

/** The pinned header's room at the top of the page's list: its first item
 *  starts with it, so the page begins under the header. */
@Composable
fun PinnedSpace() {
    // Never nothing: a list skips a first item with no height, and opens
    // past this one once the header is measured.
    Spacer(Modifier.height(LocalPinnedHeight.current.coerceAtLeast(1.dp)))
}

/** Heights last measured, by page, so a page shown again has its room
 *  from the first frame instead of jumping down into it. */
private object PinnedHeights {
    val known = HashMap<Any, Dp>()
}

/**
 * A page whose header stays where it is while the page scrolls under it:
 * Home's, Explore's and Library's title, Search's box. The header itself
 * stays clear; whatever goes up under it fades out over its bottom edge.
 * Home has its sky as a `panel` under the header. The page starts just under the header, whole; scrolled, it is
 * gone at the header's edge (a little under its chips) and fades back in
 * below it. A page runs its list up under the header (`PinnedSpace`
 * first, or `LocalPinnedHeight` added to its top padding) and hands that
 * list over as `list`.
 * Covers the status bar too, so it stands in for `StatusBar`.
 */
@Composable
fun PinnedHeaderPage(
    key: Any,
    /** The page's list: the fade comes in as it scrolls (none at the top),
     *  read while drawing so it keeps up with any fling. */
    list: LazyListState?,
    header: @Composable ColumnScope.() -> Unit,
    /** Something behind the list, its top corners round and the page's own
     *  colour round it: given how far the list is scrolled, in pixels, without end
     *  once its first item is gone. */
    panel: (@Composable (scrolled: () -> Float) -> Unit)? = null,
    body: @Composable () -> Unit,
) {
    val density = LocalDensity.current
    var height by remember(key) { mutableStateOf(PinnedHeights.known[key] ?: 0.dp) }
    // The gap under the header's chips: the page is gone there once
    // scrolled, so nothing comes up close to them.
    val gap = if (panel == null) 8.dp else 0.dp
    val fade = 20.dp
    val over = with(density) { 24.dp.toPx() }
    val shut = { list?.let { if (it.firstVisibleItemIndex > 0) 1f else (it.firstVisibleItemScrollOffset / over).coerceIn(0f, 1f) } ?: 0f }
    val scrolled = {
        if (list == null) 0f else if (list.firstVisibleItemIndex > 0) Float.POSITIVE_INFINITY
        else list.firstVisibleItemScrollOffset.toFloat()
    }
    Box(Modifier.fillMaxSize()) {
        if (panel != null && height > 0.dp) {
            Box(Modifier.fillMaxSize().padding(top = height).clip(Tonearm.pageShape)) { panel(scrolled) }
        }
        Box(
            // Not until the header is measured: it would start up under it.
            Modifier.fillMaxSize().alpha(if (height > 0.dp) 1f else 0f)
                .then(if (panel != null) Modifier.clip(remember(height) { PanelUnder(height) }) else Modifier).fadeUnder(edge = { with(density) { height.toPx() } }, amount = shut, fade = fade),
        ) {
            CompositionLocalProvider(LocalPinnedHeight provides height) { body() }
        }
        Box(
            Modifier.fillMaxWidth()
                .onSizeChanged { size ->
                    val h = with(density) { size.height.toDp() }
                    if (h != height) {
                        height = h
                        PinnedHeights.known[key] = h
                    }
                }
                // Taps on the header's empty parts stay on it, not on the
                // rows scrolled under it.
                .clickable(
                    interactionSource = remember { androidx.compose.foundation.interaction.MutableInteractionSource() },
                    indication = null,
                ) {},
        ) {
            StatusBar(false)
            Column(Modifier.fillMaxWidth().statusBarsPadding().padding(bottom = gap), content = header)
        }
    }
}

/** `Tonearm.pageShape` starting [top] down: what is over a page's panel ends
 *  where it does. */
private class PanelUnder(val top: Dp) : Shape {
    override fun createOutline(
        size: androidx.compose.ui.geometry.Size,
        layoutDirection: androidx.compose.ui.unit.LayoutDirection,
        density: androidx.compose.ui.unit.Density,
    ) = with(density) {
        val corner = androidx.compose.ui.geometry.CornerRadius(Tonearm.pageCorner.toPx())
        androidx.compose.ui.graphics.Outline.Rounded(
            androidx.compose.ui.geometry.RoundRect(
                0f, top.toPx(), size.width, size.height.coerceAtLeast(top.toPx()), topLeftCornerRadius = corner, topRightCornerRadius = corner,
            ),
        )
    }
}

/** A chip, as the desktop's: a rounded rectangle, faintly lit, lit
 *  further while pressed, and white when it is the one picked. Home's
 *  moods, Explore's pages and Search's tabs all use it. */
@Composable
fun Chip(label: String, selected: Boolean = false, onClick: () -> Unit) {
    val press = remember { MutableInteractionSource() }
    val pressed by press.collectIsPressedAsState()
    Box(
        Modifier.comesIn().height(34.dp).clip(Tonearm.iconShape).coming()
            .background(if (selected) Tonearm.text else if (pressed) Color(0x24FFFFFF) else Color(0x14FFFFFF))
            .clickable(interactionSource = press, indication = null, onClick = onClick)
            .padding(horizontal = 14.dp),
        contentAlignment = Alignment.Center,
    ) {
        Text(label, color = if (selected) Tonearm.bg else Tonearm.text, fontFamily = Tonearm.font,
            fontWeight = FontWeight.SemiBold, fontSize = 14.sp, maxLines = 1)
    }
}

/** A chip's corners, for its bones too. */
val CHIP_RADIUS = 8.dp // = Tonearm.chipShape's

/** The app's one button, as the desktop's `PillButton`: a pill, faintly
 *  lit; white for the main action, red for one that undoes something. */
@Composable
fun PillButton(
    text: String,
    primary: Boolean = false,
    /** A soft red, or with [primary], a dialog's last word on it, a solid one. */
    danger: Boolean = false,
    modifier: Modifier = Modifier,
    small: Boolean = false,
    /** Over a picture: the see-through grey of the buttons on a video. */
    overPicture: Boolean = false,
    /** Drawn before the label, 16 dp. */
    icon: (@Composable () -> Unit)? = null,
    /** 48 dp with bigger words, as the one button at the foot of a page. */
    tall: Boolean = false,
    /** Greyed and not pressable, as Continue before a sign in is done. */
    enabled: Boolean = true,
    /** The icon over the words, as a menu's big buttons. */
    stacked: Boolean = false,
    /** Read out in place of [text], where that is cut short. */
    says: String = text,
    onClick: () -> Unit,
) {
    val press = remember { MutableInteractionSource() }
    val pressed by press.collectIsPressedAsState()
    val background = when {
        !enabled -> Color(0x0AFFFFFF)
        primary && danger -> if (pressed) Color(0xFFC8102A) else Color(0xFFE91429)
        primary -> if (pressed) Color.White else Color(0xFFF0F0F3)
        danger -> if (pressed) Color(0x33FF4F6D) else Color(0x1AFF4F6D)
        overPicture -> if (pressed) Color(0xB3747474) else Color(0x995C5C5C)
        else -> if (pressed) Color(0x24FFFFFF) else Color(0x14FFFFFF)
    }
    // Words made much larger may need a second row.
    val lines = if (!stacked && LocalDensity.current.fontScale > 1.25f) 2 else 1
    val words = @Composable {
        Text(
            text,
            modifier = if (says == text) Modifier else Modifier.semantics { contentDescription = says },
            color = when {
                !enabled -> Tonearm.faint
                primary && danger -> Color.White
                primary -> Color(0xFF08080A)
                danger -> Color(0xFFFF8095)
                else -> Tonearm.text
            },
            fontFamily = Tonearm.font, fontWeight = FontWeight.SemiBold,
            fontSize = if (small || stacked) 13.sp else if (tall) 16.sp else 14.sp, maxLines = lines, textAlign = TextAlign.Center,
        )
    }
    val box = modifier.then(if (stacked) Modifier.height(STACKED) else Modifier.heightIn(min = if (small) 30.dp else if (tall) 48.dp else BUTTON))
        .clip(Tonearm.iconShape).coming().background(background)
        .clickable(enabled = enabled, interactionSource = press, indication = null, onClick = onClick)
        .padding(horizontal = if (stacked) 4.dp else if (small) 12.dp else 18.dp)
    if (stacked) {
        Column(box, Arrangement.spacedBy(7.dp, Alignment.CenterVertically), Alignment.CenterHorizontally) {
            icon?.invoke()
            words()
        }
    } else {
        // Centred when the button is made wider than its words.
        Row(box, Arrangement.spacedBy(8.dp, Alignment.CenterHorizontally), Alignment.CenterVertically) {
            icon?.invoke()
            words()
        }
    }
}

/** The height of a stacked [PillButton], for its bone too. */
val STACKED = 76.dp

/** Undo and Redo, as every editor has them (the mix editor, Edit order),
 *  greyed when there is nothing to go back or forward to. [step] is told
 *  which way: back for Undo. */
@Composable
fun UndoRedo(canUndo: Boolean, canRedo: Boolean, step: (back: Boolean) -> Unit) {
    for ((back, can) in listOf(true to canUndo, false to canRedo)) {
        Box(
            Modifier.size(36.dp).clip(Tonearm.iconShape).clickable(enabled = can) { step(back) }
                .semantics { contentDescription = if (back) "Undo" else "Redo" },
            contentAlignment = Alignment.Center,
        ) {
            Icon(
                if (back) Icons.undo else Icons.redo,
                role = IconRole.Control,
                tone = IconTone.Idle,
                modifier = Modifier.alpha(if (can) 1f else 0.35f),
            )
        }
    }
}

/** Developer accounts: how the Auto mix just heard was, in one tap
 *  (docs/automix-plan.md, step 3). Shown in Now playing, in place of its
 *  panel buttons, for 20 seconds after the mix ends. */
@Composable
fun RateMixStrip(core: uniffi.tonearm_android.Tonearm, onDone: () -> Unit) {
    val scope = rememberCoroutineScope()
    fun rate(key: String?) {
        onDone()
        scope.launch(kotlinx.coroutines.Dispatchers.IO) { runCatching { core.rateMix(key) } }
    }
    Row(
        Modifier.fillMaxWidth(),
        horizontalArrangement = Arrangement.spacedBy(6.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        listOf("good" to "Good mix", "early" to "Early", "late" to "Late", "beats" to "Beats off").forEach { (key, label) ->
            PillButton(label, small = true) { rate(key) }
        }
        Spacer(Modifier.weight(1f))
        CloseButton({ rate(null) }, tone = IconTone.Idle)
    }
}

// ------------------------------------------------------------------- pages

/** Songs just added to one of the user's playlists, from anywhere (a song
 *  menu, Recommended): that playlist's page, if open, puts each at the end
 *  of its list at once. Safe from any thread. */
object PlaylistAdds {
    class Added(val playlistId: String, val item: Item)
    val flow = kotlinx.coroutines.flow.MutableSharedFlow<Added>(extraBufferCapacity = 16)

    /** [item] went into [playlistId] (with or without its "VL") at place
     *  [setVideoId], null when it was in there already (the page then
     *  lists it already) or YouTube Music didn't say. */
    fun added(playlistId: String, item: Item, setVideoId: String?) {
        PageCache.forgetPlaylist(playlistId)
        flow.tryEmit(Added(playlistId.removePrefix("VL"), item.copy(setVideoId = setVideoId)))
    }
}

/** Pages loaded lately, by `PageView`'s key. A page kept for under ten minutes shows as it was; an older one
 *  shows at once too while a newer one loads over it. Read and written on
 *  the main thread only. */
object PageCache {
    private const val FRESH_MS = 10 * 60_000L
    private const val MOST = 30

    class Entry(val page: Page, val at: Long) {
        fun fresh() = System.currentTimeMillis() - at < FRESH_MS
    }

    private val entries = object : LinkedHashMap<Any, Entry>(16, 0.75f, true) {
        override fun removeEldestEntry(eldest: MutableMap.MutableEntry<Any, Entry>?) = size > MOST
    }

    fun get(key: Any): Entry? = entries[key]

    /** Just loaded: kept as new. */
    fun loaded(key: Any, page: Page) {
        // Opened offline, it may be only what is downloaded: loaded again
        // the next time.
        entries[key] = Entry(page, if (Connection.online) System.currentTimeMillis() else 0L)
    }

    /** The same page grown by more shelves: as old as it was. */
    fun update(key: Any, page: Page) {
        val old = entries[key] ?: return
        if (old.page !== page) entries[key] = Entry(page, old.at)
    }

    /** Every page, so the app reopens as if started anew (`Reopen`). */
    fun clear() = entries.clear()

    /** A song went into playlist [playlistId] (with or without its "VL"):
     *  its kept page is out of date, so it loads again when next opened.
     *  Safe from any thread. */
    fun forgetPlaylist(playlistId: String) {
        val bare = playlistId.removePrefix("VL")
        android.os.Handler(android.os.Looper.getMainLooper()).post {
            entries.keys.removeAll { key ->
                val route = (key as? Pair<*, *>)?.first ?: key
                route is Route && route.id.removePrefix("VL") == bare
            }
        }
    }
}

/** The songs listed down a page, for its play button. */
fun Page.songs(): List<Item> = shelves.songs()

private fun List<Shelf>.songs(): List<Item> =
    filter { it.layout == ShelfLayout.LIST }.flatMap { s -> s.items.filter { it.videoId != null || s.blank } }

/**
 * A page of shelves, loaded with `load`, with more shelves loaded as it is
 * scrolled to the end. `top` goes above the shelves.
 */
@Composable
fun PageView(
    key: Any,
    /** Can hand over the page as far as it is here while the rest comes, with
     *  blanks in it (`Shelf.blank`), as Home does. */
    load: suspend (soFar: (Page) -> Unit) -> Page,
    more: suspend (String) -> Page,
    actions: Actions,
    /** Above the shelves. Given null while the page loads, when
     *  `topWhileLoading`: Home and Library keep their heading (and Home its
     *  chips) up then, with only what is under them loading. */
    top: (@Composable (Page?) -> Unit)? = null,
    topWhileLoading: Boolean = false,
    /** What stands in for the page while it loads (the core's `bones`). */
    blank: Blank = Blank.SHELVES,
    /** What stands in while it loads, where `blank` has nothing like it. */
    standIn: (() -> Page)? = null,
    /** What `top` has already, which the shelves leave out (`Page.under`). */
    above: Set<String> = emptySet(),
    /** Loads the page again when it goes up, with the one there staying up. */
    round: Int = 0,
    /** The id and params the page was opened with, for its own menu. */
    pageId: String? = null,
    pageParams: String? = null,
    /** The page runs up under the status bar, and `StatusBar` goes over
     *  it: Home, Explore and the pages opened from them. */
    underStatusBar: Boolean = false,
    /** Stays put over the page as it scrolls (`PinnedHeaderPage`): Home's
     *  title. Given null while the page loads. `top` then starts
     *  with `PinnedSpace`. Stands in for `underStatusBar`. */
    pinned: (@Composable ColumnScope.(Page?) -> Unit)? = null,
    /** The page is a panel under its pinned header, with this behind it:
     *  Home's sky. See `PinnedHeaderPage`. */
    panel: (@Composable (scrolled: () -> Float) -> Unit)? = null,
    /** The list's scroll, when the page sits under a header of the
     *  screen's own (Search's box and tabs) that fades it, or keeps its
     *  place from one page to the next (Home's moods). */
    listState: LazyListState? = null,
    /** Said in the middle of the page when it loads with nothing on it:
     *  a search that found nothing. */
    empty: String? = null,
    /** Back, as a button at the top left: a page opened from another. */
    onBack: (() -> Unit)? = null,
) {
    var scrolled by remember(key) { mutableStateOf(false) }
    var shown by remember(key) { mutableStateOf<Page?>(null, referentialEqualityPolicy()) }
    // One scroll for the page, loading or loaded, made here so a pinned
    // header knows where the page is from its first frame: coming back to a
    // tab scrolled down, it was clear for a frame over the page.
    val list = listState ?: rememberPageScroll(key, key)
    // The list's search, drawn over the whole page, its back button too.
    val find = remember(key) { PageFind() }
    if (pinned != null) {
        PinnedHeaderPage(pinnedKey(key), list, header = { pinned(shown) }, panel = panel) {
            PageViewBody(key, load, more, actions, top, topWhileLoading, blank, standIn, above, round, pageId, pageParams, list, find, { shown = it }) { scrolled = it }
        }
        return
    }
    Box(Modifier.fillMaxSize()) {
        PageViewBody(key, load, more, actions, top, topWhileLoading, blank, standIn, above, round, pageId, pageParams, list, find, { shown = it }) { scrolled = it }
        if (empty != null && shown?.shelves?.all { it.items.isEmpty() } == true) {
            NoResults(empty, "Check the spelling, or try another tab.")
        }
        // A page with a bar (`PinnedBar`) fades under it instead: the strip
        // stays clear, never cutting to dark over the art.
        if (underStatusBar) StatusBar(scrolled && shown?.header == null)
        onBack?.let { CornerButton(Icons.left, it, clear = isSlim(pageId)) }
        val songs = find.songs
        if (find.open && songs != null) FindScreen(songs, find.hint, actions, find.rows) { find.open = false }
    }
}

/** Where a page is scrolled to. It goes with this visit to it, as all it
 *  saves does (`App`'s `kept`): Back or its tab finds it as it was left, and
 *  opened anew it starts at its top, as does one that has to load again.
 *  A change of [inputs] starts it at the top too. */
@Composable
fun rememberPageScroll(key: Any, vararg inputs: Any?): LazyListState =
    rememberSaveable(
        *inputs,
        saver = listSaver<LazyListState, Int>(
            save = { listOf(it.firstVisibleItemIndex, it.firstVisibleItemScrollOffset) },
            restore = { if (PageCache.get(key) == null) LazyListState() else LazyListState(it[0], it[1]) },
        ),
    ) { LazyListState() }

/** A list page's search screen (`FindScreen`): whether it is open, and
 *  what it searches, kept up to date by the page as it changes. */
class PageFind {
    var open by mutableStateOf(false)
    /** The page's songs, in its sort. */
    var songs by mutableStateOf<Shelf?>(null)
    var hint = ""
    /** Draws songs found as the page draws its own, with the actions given. */
    var rows: LazyListScope.(Shelf, Actions) -> Unit = { _, _ -> }
}

/** What a page puts on its list, loading or loaded. */
private class PageRows(
    val edit: OrderEdit? = null,
    /** The page's bar, which the list fades out under. */
    val pin: PinnedHeader? = null,
    val slim: Boolean = false,
    val behind: @Composable () -> Unit = {},
    /** Over the list, the last thing drawn. */
    val over: @Composable BoxScope.() -> Unit = {},
    val rows: LazyListScope.() -> Unit,
)

/** One measured height for all of a tab's pages (Home and its chips). */
private fun pinnedKey(key: Any): Any = if (key is Pair<*, *>) "home" else key

@Composable
@OptIn(androidx.compose.material3.ExperimentalMaterial3Api::class)
private fun PageViewBody(
    key: Any,
    load: suspend (soFar: (Page) -> Unit) -> Page,
    more: suspend (String) -> Page,
    actions: Actions,
    top: (@Composable (Page?) -> Unit)?,
    topWhileLoading: Boolean,
    blank: Blank,
    blankPage: (() -> Page)?,
    above: Set<String>,
    round: Int,
    pageId: String?,
    pageParams: String?,
    /** Where the page is scrolled to. */
    state: LazyListState,
    /** The list's search, which the page fills. */
    find: PageFind,
    /** The page once loaded, for a pinned header. */
    onPage: (Page?) -> Unit,
    /** Whether the list is scrolled off its top, as it changes. */
    onScrolled: (Boolean) -> Unit,
) {
    // Shown again at once when it was loaded lately: going to another tab,
    // or into an album and back, takes the page off the screen, and it
    // would otherwise load again from nothing.
    val kept = remember(key) { PageCache.get(key) }
    var page by remember(key) { mutableStateOf(kept?.page) }
    var error by remember(key) { mutableStateOf<String?>(null) }
    var loadingMore by remember(key) { mutableStateOf(false) }
    // The button at the top right tapped before the page came, which opens
    // once it has.
    var early by remember(key) { mutableStateOf<Corner?>(null) }
    // Each try to load: Try again, or the phone coming back online, makes
    // another.
    var attempt by remember(key) { mutableIntStateOf(0) }
    // The tries and rounds seen to: only a new one, or a page out of date by
    // the time it is back in sight, loads.
    val seen = remember(key) { intArrayOf(0, round) }
    LaunchedEffect(key, attempt, round, LocalPageVisit.current) {
        val now = PageCache.get(key)
        if (attempt == seen[0] && round == seen[1] && now?.fresh() == true) {
            if (page !== now.page) page = now.page
            return@LaunchedEffect
        }
        seen[0] = attempt
        seen[1] = round
        // Its blanks are up, so what takes their place fades in.
        val waited = page?.shelves?.any { it.blank } != false
        var whole = false
        try {
            page = load { soFar ->
                launch {
                    // A kept page stays up until the newer one is whole.
                    if (whole || !waited) return@launch
                    Arriving.begin()
                    page = soFar
                }
            }.also { PageCache.loaded(key, it) }
            whole = true
            if (waited) Arriving.begin()
            error = null
        } catch (e: kotlinx.coroutines.CancellationException) {
            throw e
        } catch (e: Exception) {
            whole = true
            if (waited) page = null
            // A kept page stays up when the newer one will not load.
            if (page == null) error = e.message ?: "Couldn't load this page"
            early = null
        }
    }
    // Failed offline: loads by itself once there is a connection again.
    // So does one opened offline, which may be only what is downloaded.
    val online = Connection.online
    LaunchedEffect(online) {
        if (online && (page?.let { PageCache.get(key)?.at == 0L } ?: (error != null))) {
            error = null
            attempt++
        }
    }
    // And one that failed while the phone slept, which holds back an app's
    // connection without calling it gone, once Tonearm is back on screen.
    val lifecycle = androidx.lifecycle.compose.LocalLifecycleOwner.current.lifecycle
    LaunchedEffect(lifecycle, key) {
        lifecycle.repeatOnLifecycle(androidx.lifecycle.Lifecycle.State.STARTED) {
            if (Connection.online && error?.let(::isNetworkFailure) == true) {
                error = null
                attempt++
            }
        }
    }
    // More shelves scrolled into: kept with the page.
    LaunchedEffect(key, page) { page?.takeIf { it.shelves.none { s -> s.blank } }?.let { PageCache.update(key, it) } }
    val shown = remember(page, above) { page?.under(above) }
    SideEffect { onPage(shown) }
    // `state`: one scroll for the page, loading or loaded. The skeleton
    // scrolls, and the page comes in where it was scrolled to.
    LaunchedEffect(state) {
        snapshotFlow { state.scrolledDown() }
            .collect { onScrolled(it) }
    }
    val drawn: PageRows? = when {
        // A page that keeps its top while loading keeps it on failing too:
        // Library's way to Downloads stays there offline.
        // On the list, so what doesn't fit over the player scrolls.
        error != null && shown == null -> {
            val message = error!!
            val kept = topWhileLoading && top != null
            PageRows {
                if (kept) item(key = "top", contentType = "top") { top(null) }
                item(key = "failed") {
                    LoadFailed(
                        message,
                        onDownloads = { actions.open(DOWNLOADS_ROUTE, null, "Downloads") },
                        modifier = if (kept) Modifier.fillMaxWidth() else Modifier.fillParentMaxSize(),
                    ) {
                        error = null
                        attempt++
                    }
                }
            }
        }
        shown == null -> {
            val standIn = remember(key, blank) { blankPage?.invoke() ?: uniffi.tonearm_android.blankPage(blank, actions.signedIn) }
            val mixes = remember(key) { pageId != null && actions.playlistMixes(pageId) }
            val own = pageId != null && OwnPlaylists.has(pageId)
            val slim = isSlim(pageId)
            val pin = remember(key) {
                PinnedHeader().apply {
                    if (slim) startInBar()
                    title = "Liked songs by an artist"
                    play = {}
                    standIn.header?.let { corners = cornersOf(pageId, it.banner, own) }
                    onCorner = { early = it }
                }
            }
            LaunchedEffect(early) {
                pin.waiting = null
                delay(300)
                pin.waiting = early
            }
            PageRows(over = {
                if (slim) Bones { PinnedBar(pin) }
                else if (pin.corners.isNotEmpty()) CornerButtons(pin, 1f)
            }) {
                if (topWhileLoading) item(key = "top", contentType = "top") { top?.invoke(null) }
                // There is no saving one of the user's own.
                standIn.header?.let { if (own) it.copy(saved = null) else it }?.let { h ->
                    item(key = "header") {
                        Bones {
                            PageHeader(h, standIn.songs(), actions, canMix = h.canMix, mixing = mixes,
                                pageId = if (blank == Blank.SPOTIFY) "spotify:" else pageId?.takeIf { slim }, pin = pin, play = {})
                        }
                    }
                }
                // A playlist's songs have a menu at their end.
                val list = if (standIn.header?.label == "Playlist") "" else null
                standIn.shelves.forEach { shelf(it, actions, mixing = mixes, playlistId = list, artist = blank == Blank.ARTIST) }
            }
        }
        else -> {
            val header = shown.header
            val playlistId = header?.playlistId
            // A playlist or album's songs can be sorted and searched, as on
            // the desktop: Sort by from the top right, and the search on a
            // screen of its own (`FindScreen`).
            val findable = header != null && !header.banner
            var sortPick by remember(key) { mutableIntStateOf(0) }
            val sortNames = remember(header?.label) { uniffi.tonearm_android.songSorts(header?.label in ALBUM_LABELS) }
            // The track list: the page's first list of songs.
            val tracks = shown.shelves.indexOfFirst { it.layout == ShelfLayout.LIST }
            // The track list in the sort picked, by the shared core's rules,
            // sorted again only when the list or the sort changes. The order
            // that mixes best reads every song's analysis, so it is worked
            // out off the main thread once all the list is here, the list as
            // it was until it is.
            val sortsByMix = remember(sortPick) { uniffi.tonearm_android.songSortIsMix(sortPick.toUInt()) }
            val sortedNow = remember(shown, sortPick, tracks) {
                val items = shown.shelves.getOrNull(tracks)?.items.orEmpty()
                if (sortPick == 0 || sortsByMix) items
                else uniffi.tonearm_android.songSortOrder(items, sortPick.toUInt()).map { items[it.toInt()] }
            }
            // Each try at the next shelves; a failed one is tried again a
            // few times, then left to Try again at the end of the list.
            var moreAttempt by remember(key) { mutableIntStateOf(0) }
            var moreFailures by remember(key) { mutableIntStateOf(0) }
            val moreStuck = moreFailures >= MORE_RETRIES
            val whole = shown.continuation == null || moreStuck
            // The songs sorted so, and the page they were sorted for.
            val sortedByMix by produceState<Pair<Page, List<Item>>?>(null, shown, sortPick, tracks, whole) {
                val items = shown.shelves.getOrNull(tracks)?.items.orEmpty()
                if (!sortsByMix) value = null
                else if (whole) value = shown to withContext(Dispatchers.Default) {
                    uniffi.tonearm_android.songSortOrder(items, sortPick.toUInt()).map { items[it.toInt()] }
                }
            }
            val sorting = sortsByMix && sortedByMix?.first !== shown
            val sorted = sortedByMix?.second?.takeIf { sortsByMix } ?: sortedNow
            // The page's shelves as shown: the track list sorted.
            val listed = remember(shown, sorted, sortPick, tracks) {
                if (tracks < 0 || sortPick == 0) shown.shelves
                else shown.shelves.mapIndexed { i, shelf -> if (i == tracks) shelf.copy(items = sorted) else shelf }
            }
            // Any playlist can mix, as on the desktop: Replay Mix too, not
            // only the user's own.
            // A Spotify playlist mixes too: its mix mode is kept under its
            // page id ("spotify:..."), as a YouTube Music one's under its id.
            val spotifyPage = pageId?.takeIf { it.startsWith("spotify:") && header != null && header.label != "Artist" }
            val mixId = playlistId ?: spotifyPage
            val canMix = (header?.canMix == true || spotifyPage != null) && mixId != null
            // Tonearm Mixes always mix.
            val mixLocked = header?.mixLocked == true
            // A playlist's songs play from it, and a Tonearm mix's, so
            // they mix.
            val sourcePlaylist = playlistId?.takeIf { header.label == "Playlist" || mixLocked }
            // Sorted, a Spotify playlist's songs play as they are shown too.
            val sortedPlaylist = sourcePlaylist ?: spotifyPage.takeIf { sortPick != 0 }
            val spotifySongs = if (pageId?.startsWith("spotify:") == true) shown.shelves.getOrNull(tracks)?.items.orEmpty() else emptyList()
            // The user's own playlist, on YouTube Music or Spotify: songs can come out.
            val canRemove = header?.editable == true && playlistId != null
            var removing by remember(key) { mutableStateOf<Item?>(null) }
            // Edit order, from the page's menu: on this page, its song rows
            // with handles and a bar over the list. Null when not editing.
            var ordering by remember(key) { mutableStateOf<OrderEdit?>(null) }
            var discardAsk by remember(key) { mutableStateOf(false) }
            LaunchedEffect(key, playlistId) {
                val bare = playlistId?.removePrefix("VL") ?: return@LaunchedEffect
                EditOrder.flow.collect {
                    val p = page ?: return@collect
                    if (it != bare || !canRemove || ordering != null) return@collect
                    if (p.continuation != null) {
                        actions.notify("The rest of the playlist is still loading. Try again in a moment.")
                        return@collect
                    }
                    val songs = p.songs()
                    if (songs.size < 2 || songs.any { s -> s.setVideoId == null }) {
                        actions.notify("The order of this playlist can't be changed here.")
                        return@collect
                    }
                    ordering = OrderEdit(songs)
                }
            }
            // Back with songs moved asks first.
            androidx.activity.compose.BackHandler(enabled = ordering != null) {
                val edit = ordering ?: return@BackHandler
                if (edit.saving) return@BackHandler
                if (edit.moved > 0) discardAsk = true else ordering = null
            }
            val orderScope = rememberCoroutineScope()
            val saveOrder: (OrderEdit) -> Unit = { edit ->
                val id = playlistId
                if (id != null) {
                    edit.saving = true
                    orderScope.launch {
                        try {
                            withContext(Dispatchers.IO) {
                                actions.reorderPlaylist(
                                    id,
                                    edit.songs.map { it.setVideoId!! },
                                    edit.shown().map { it.setVideoId!! },
                                )
                            }
                            actions.notify("Saved the new order")
                            ordering = null
                            // The page as YouTube Music has it now.
                            runCatching { page = load {}.also { PageCache.loaded(key, it) } }
                        } catch (e: kotlinx.coroutines.CancellationException) {
                            throw e
                        } catch (e: Exception) {
                            actions.notify(e.message?.let { "Couldn't save the new order. $it" } ?: "Couldn't save the new order")
                        } finally {
                            edit.saving = false
                        }
                    }
                }
            }
            val scope = rememberCoroutineScope()
            var mixing by remember(key, mixId) { mutableStateOf<Boolean?>(canMix && (mixLocked || actions.playlistMixes(mixId))) }
            val mixLevel = remember(key, mixId) { Animatable(if (mixing == true) 1f else 0f) }
            LaunchedEffect(mixLevel, mixing) { mixLevel.animateTo(if (mixing == true) 1f else 0f, tween(MIX_MS, easing = FastOutSlowInEasing)) }
            val mixShown by remember(mixLevel) { derivedStateOf { mixLevel.value > 0f } }
            var mixRefresh by remember(key) { mutableIntStateOf(0) }
            var mixRows by remember(key) { mutableStateOf<Map<Pair<String, String?>, MixRow>>(emptyMap()) }
            val songs = remember(shown) { shown.songs() }
            val adders = remember(shown) { uniffi.tonearm_android.showsAdders(shown) }
            val songIds = remember(songs) { songs.mapNotNull { it.videoId } }
            // In the order shown, which is the order they play and mix in.
            val mixSongs = remember(listed) { listed.songs().filter { it.videoId != null } }
            // A song added to this playlist from anywhere shows at once at
            // the end of its list, where YouTube Music puts it. Not while
            // more of the list is to load: it comes with the rest.
            LaunchedEffect(key, playlistId) {
                val bare = playlistId?.removePrefix("VL") ?: return@LaunchedEffect
                PlaylistAdds.flow.collect { added ->
                    val p = page ?: return@collect
                    if (added.playlistId != bare || p.continuation != null) return@collect
                    if (p.songs().any { it.videoId == added.item.videoId }) return@collect
                    // The track list: a playlist's first list shelf.
                    val tracks = p.shelves.indexOfFirst { it.layout == ShelfLayout.LIST }
                    if (tracks < 0) return@collect
                    page = p.copy(shelves = p.shelves.mapIndexed { i, s ->
                        if (i == tracks) s.copy(items = s.items + added.item) else s
                    })
                }
            }
            val mixItems = remember(songs) { songs.mapNotNull { item -> item.videoId?.let { it to item } }.toMap() }
            // Again after a sync, which can bring mix mode from another device.
            LaunchedEffect(canMix, mixId, MixSaves.synced) {
                mixing = if (canMix) {
                    mixLocked || withContext(Dispatchers.IO) { actions.playlistMixEnabled(mixId) }
                } else {
                    false
                }
            }
            LaunchedEffect(canMix, mixId, mixing, mixSongs, mixRefresh, MixSaves.count) {
                if (!canMix || mixing != true) {
                    // Kept while they fold away.
                    snapshotFlow { mixLevel.value }.first { it == 0f }
                    mixRows = emptyMap()
                    return@LaunchedEffect
                }
                // Again whenever an analysis moves, for as long as the
                // playlist is open: one can start any time, from the mix
                // editor or a song played elsewhere.
                var seen: ULong? = null
                while (true) {
                    val version = withContext(Dispatchers.IO) { actions.analysisVersion() }
                    if (version != seen) {
                        seen = version
                        val rows = withContext(Dispatchers.IO) { actions.mixRows(mixId, mixSongs) }
                        mixRows = rows.associateBy { it.fromVideoId to it.toVideoId }
                    }
                    delay(500)
                }
            }
            // "Recommended" under a playlist of the user's own, as on the
            // desktop: once the whole playlist is in, songs like it, each
            // with Add, and Refresh for others. Null while they load.
            // An empty one too, from what was played lately (issue #11).
            val canRecommend = canRemove && shown.continuation == null
            val emptyOwn = canRemove && songs.isEmpty()
            var recommended by remember(key) { mutableStateOf<List<Item>?>(null) }
            var recommendedBefore by remember(key) { mutableStateOf(emptySet<String>()) }
            var recommendRefresh by remember(key) { mutableIntStateOf(0) }
            var recommendFailed by remember(key) { mutableStateOf<String?>(null) }
            RetryOnline(recommendFailed != null) { recommendRefresh++ }
            LaunchedEffect(canRecommend, recommendRefresh) {
                if (!canRecommend) return@LaunchedEffect
                recommended = null
                recommendFailed = null
                val found = try {
                    withContext(Dispatchers.IO) { actions.recommended(songIds, recommendedBefore.toList()) }
                } catch (e: kotlinx.coroutines.CancellationException) {
                    throw e
                } catch (e: Exception) {
                    recommendFailed = failureText(e.message, "Couldn't load suggestions")
                    emptyList()
                }
                recommendedBefore = recommendedBefore + found.mapNotNull { it.videoId }
                recommended = found
            }
            // A Spotify playlist's rows become playable as they match.
            val spotifyId = pageId?.takeIf { it.startsWith("spotify:") }
            LaunchedEffect(key, spotifyId) {
                if (spotifyId == null) return@LaunchedEffect
                var seen = UInt.MAX_VALUE
                var searched = false
                while (true) {
                    val matches = withContext(Dispatchers.IO) { actions.spotifyMatches(spotifyId, seen) }
                    if (matches != null) {
                        seen = matches.done
                        page = page?.let { p ->
                            p.copy(shelves = p.shelves.mapIndexed { i, shelf -> if (i == 0) shelf.copy(items = matches.items) else shelf })
                        }
                        if (matches.left > 0u) searched = true
                        else {
                            val missing = matches.missing.toInt()
                            if (searched && missing > 0) {
                                actions.notify(
                                    if (missing == 1) "1 song here isn't on YouTube Music"
                                    else "$missing songs here aren't on YouTube Music"
                                )
                            }
                            break
                        }
                    }
                    delay(1000)
                }
            }
            // Near the end: the next shelves.
            val nearEnd by remember(key) {
                derivedStateOf {
                    val last = state.layoutInfo.visibleItemsInfo.lastOrNull()?.index ?: 0
                    last >= state.layoutInfo.totalItemsCount - 3
                }
            }
            // One loader for the page's life, watching for the end. It sees a
            // load through even while the list scrolls on, then looks again,
            // so a long playlist loads page after page to its last song.
            // (Started afresh on every change, a scroll cancelled the load
            // under way, and the list could stop partway down for good.)
            // A playlist or album (a page with a header) doesn't wait for the
            // end: each next batch is fetched as soon as the one before is in,
            // under the reader, so a fling to the bottom finds its songs there
            // rather than rows still loading. A feed (Home, a mood) runs on
            // without end, so it still loads only as it is scrolled.
            var eagerStarted by remember(key) { mutableStateOf(false) }
            LaunchedEffect(key) {
                snapshotFlow { Triple(nearEnd, page?.continuation, moreAttempt) }.collect { (near, token, _) ->
                    val current = page
                    val eager = current?.header != null
                    if ((!near && !eager) || token == null || current == null || moreFailures >= MORE_RETRIES) return@collect
                    // The first page drawn before the connection goes on the
                    // second, so a ready screen never feels still loading.
                    if (eager && !eagerStarted) {
                        eagerStarted = true
                        delay(150)
                    }
                    loadingMore = true
                    try {
                        val next = more(token)
                        page = current.copy(shelves = joined(current.shelves, next.shelves), continuation = next.continuation)
                        moreFailures = 0
                    } catch (e: kotlinx.coroutines.CancellationException) {
                        throw e
                    } catch (e: Exception) {
                        // A slow or dropped connection: keep the way on, and
                        // try again in a moment.
                        moreFailures++
                        uniffi.tonearm_android.moreRetryAfterMs(moreFailures.toUInt())?.let { wait ->
                            delay(wait.toLong())
                            moreAttempt++
                        }
                    } finally {
                        loadingMore = false
                    }
                }
            }
            // Stuck for want of a connection: carries on once it is back.
            LaunchedEffect(online, moreStuck) {
                if (online && moreStuck) {
                    moreFailures = 0
                    moreAttempt++
                }
            }
            val pin = remember(key) {
                PinnedHeader().apply {
                    saved = shown.header?.saved
                    followed = shown.header?.followed
                    // Opened again scrolled past the header, which isn't drawn
                    // to say where it is: the bar starts as past it, filled in
                    // with the title and play button, as it was left.
                    if (state.firstVisibleItemIndex > 0 || isSlim(pageId)) startInBar()
                }
            }
            // Play pressed while the order is worked out: starts once it is,
            // unless something else was played or it took too long.
            var playSorted by remember(key) { mutableStateOf(false) }
            // A sort just picked: the queue follows once it is worked out for
            // the whole list, if it plays from here.
            var queueFollows by remember(key) { mutableStateOf(false) }
            LaunchedEffect(queueFollows, sorting, whole, sorted) {
                if (!queueFollows || sorting || !whole) return@LaunchedEffect
                queueFollows = false
                if (isPlayingList(pageId, playlistId)) actions.followOrder(listed.songs())
            }
            val play = shown.header?.let { h ->
                val start = pagePlay(h, listed.songs(), pageId, actions, sorted = sortPick != 0)
                LaunchedEffect(playSorted, sorting) {
                    if (!playSorted || sorting) return@LaunchedEffect
                    playSorted = false
                    if (PlayState.starting == listKey(pageId)) start?.invoke()
                }
                if (start == null || !sorting || isPlayingList(pageId, h.playlistId)) start
                else ({
                    PlayState.starting = listKey(pageId)
                    playSorted = true
                })
            }
            // What the bar shows comes from the page, whether or not its
            // header is drawn.
            shown.header?.let { h ->
                val openLinks = artistLinksOpener(h.channelId.takeIf { h.banner }, actions::notify)
                val fill = {
                    pin.title = h.title
                    pin.play = play
                    pin.sorting = sorting
                    pin.mixed = mixing == true
                    pin.ids = listOf(pageId, h.playlistId)
                    if (play == null) pin.playTop = Float.NEGATIVE_INFINITY
                    pin.corners = cornersOf(pageId, h.banner, own = h.editable && h.playlistId != null, links = openLinks != null)
                    pin.onCorner = { corner -> when (corner) {
                        Corner.SEARCH -> find.open = true
                        Corner.SORT -> {
                            // Each sort has an icon of what it sorts by, as on the desktop,
                            // and the order that mixes best the Mix mark.
                            val marks = sortNames.indices.associateWith { i ->
                                if (uniffi.tonearm_android.songSortIsMix(i.toUInt())) Icons.mix
                                else when (sortNames[i]) {
                                    "Title" -> Icons.text
                                    "Artist" -> Icons.artist
                                    "Album" -> Icons.album
                                    "Duration" -> Icons.clock
                                    else -> Icons.listNumbers
                                }
                            }
                            Choices.open = ChoiceRequest("Sort by", sortNames, sortPick, marks) {
                                sortPick = it
                                queueFollows = true
                            }
                        }
                        Corner.EDIT -> actions.editPlaylist(h)
                        Corner.LINKS -> openLinks?.invoke()
                        Corner.MENU -> {
                            val item = h.asItem(pin.saved, pageId, pageParams)
                            if (h.banner) actions.pageMenu(item, pin.followed == true) else actions.menu(item)
                        }
                    } }
                }
                // Before the first frame too, which a side effect comes after.
                remember(pin) { fill() }
                SideEffect {
                    fill()
                    if (Corner.EDIT in pin.corners) h.playlistId?.let { OwnPlaylists.add(it) }
                }
                LaunchedEffect(pin) {
                    early?.takeIf { it in pin.corners }?.let { pin.onCorner(it) }
                    early = null
                }
            }
            ArrivesAfter(loadingMore)
            ArrivesAfter(canRecommend && recommended == null)
            val edit = ordering
            val orderRowPx = with(LocalDensity.current) { ORDER_ROW.toPx() }
            val rows: LazyListScope.() -> Unit = {
                // Only on a page without a header: every page with one draws
                // nothing there, and an empty first item made the list
                // count its top as scrolled past, so the status bar went
                // solid over the banner.
                if (shown.header == null) top?.let { t -> item(key = "top", contentType = "top") { t(shown) } }
                shown.header?.let { h ->
                    item(contentType = "header") {
                        PageHeader(
                            h,
                            shown.songs(),
                            actions,
                            canMix = canMix,
                            mixing = mixing,
                            onMixToggle = { on ->
                                val id = mixId ?: return@PageHeader
                                mixing = on
                                actions.setPlaylistMix(id, on) { mixRefresh++ }
                            },
                            pageId = pageId,
                            pageParams = pageParams,
                            pin = pin,
                            play = play,
                        )
                    }
                }
                // A page that is one row of cards, as "Show all" opens:
                // the cards wrap down the page, as the desktop's do.
                // Any such page: one shelf, and what scrolling loads under it
                // (more of the same, untitled), so it doesn't switch back to
                // one long row as more comes.
                val wrap = shown.header == null && shown.shelves.isNotEmpty() &&
                    shown.shelves.drop(1).all { it.title.isEmpty() }
                // Edit order: the songs, in their new order, take the place
                // of the playlist's lists of songs.
                var orderShown = false
                listed.forEachIndexed { n, part ->
                    if (edit != null && part.layout == ShelfLayout.LIST) {
                        if (!orderShown) orderRows(edit, orderRowPx)
                        orderShown = true
                        return@forEachIndexed
                    }
                    val follows = listed.asSequence().drop(n + 1).filter { later -> later.layout == ShelfLayout.LIST }
                        .flatMap { later -> later.items }.firstNotNullOfOrNull { song -> song.videoId }
                    shelf(part, actions, mixing == true || mixShown, { mixLevel.value }, mixRows, follows, sortedPlaylist, mixItems, spotifyId, spotifySongs,
                        onRemove = if (canRemove) ({ removing = it }) else null,
                        artist = shown.header?.label == "Artist" && spotifyId == null, wrap = wrap, adders = adders)
                }
                // The next shelves on their way: rows of bones, as the
                // desktop shows under a list still loading.
                if (loadingMore) items(3) { BlankRow(it + 5) }
                // An artist's words about themselves, at the page's foot.
                val about = shown.header?.takeIf { it.banner && shown.continuation == null }?.about.orEmpty()
                if (about.isNotEmpty()) {
                    item(contentType = "title") { SectionHeader("About", onShowAll = null) }
                    item(contentType = "about") {
                        Dim(about, 14.sp, lines = 100, modifier = Modifier.padding(horizontal = 16.dp).padding(bottom = 16.dp))
                    }
                }
                // The user's own playlist with nothing in it yet: says so,
                // with songs to add under it.
                if (emptyOwn) {
                    item(contentType = "empty") {
                        Column(
                            Modifier.fillMaxWidth().padding(horizontal = 32.dp, vertical = 28.dp),
                            horizontalAlignment = Alignment.CenterHorizontally,
                        ) {
                            Title("Let’s find something for your playlist", size = 18.sp, weight = FontWeight.Bold, lines = 2)
                            Spacer(Modifier.height(6.dp))
                            Dim("Add songs from below, or from any song’s menu with Add to playlist.", 14.sp, lines = 3)
                        }
                    }
                }
                if (canRecommend) {
                    item(contentType = "title") {
                        Column(Modifier.fillMaxWidth().padding(start = 16.dp, end = 16.dp, top = 28.dp, bottom = 10.dp)) {
                            Title(if (emptyOwn) "Add songs" else "Recommended", size = 20.sp, weight = FontWeight.Bold)
                            Dim(if (emptyOwn) "Based on what you’ve played lately" else "Based on what’s in this playlist")
                        }
                    }
                    val picks = recommended
                    when {
                        // One for each song to come (the core's `SHOWN`),
                        // so nothing moves as they land.
                        picks == null -> items(10) { BlankRow(it + 2) }
                        picks.isEmpty() -> item(contentType = "note") {
                            Dim(recommendFailed ?: "No suggestions right now. Try Refresh.", lines = 3, modifier = Modifier.padding(horizontal = 16.dp, vertical = 12.dp))
                        }
                        else -> items(picks, key = { "rec:" + (it.videoId ?: it.title) }, contentType = { "recommended" }) { item ->
                            Row(verticalAlignment = Alignment.CenterVertically) {
                                Box(Modifier.weight(1f)) {
                                    ItemRow(
                                        item,
                                        playing = item.videoId != null && item.videoId == actions.playing,
                                        onClick = { actions.playList(listOf(item), 0) },
                                        onPlay = { actions.menu(item) },
                                    )
                                }
                                // Into the playlist, and out of the section at
                                // once, so it can't go in twice.
                                PillButton("Add", modifier = Modifier.padding(end = 12.dp)) {
                                    if (item.videoId == null) return@PillButton
                                    recommended = recommended?.filter { it !== item }
                                    scope.launch {
                                        try {
                                            withContext(Dispatchers.IO) { actions.addToPlaylistNow(playlistId, item) }
                                            actions.notify("Added ${item.title} to this playlist")
                                        } catch (e: kotlinx.coroutines.CancellationException) {
                                            throw e
                                        } catch (e: Exception) {
                                            actions.notify(e.message ?: "Couldn't add that")
                                        }
                                    }
                                }
                            }
                        }
                    }
                    item(contentType = "refresh") {
                        Box(Modifier.fillMaxWidth().padding(vertical = 12.dp), contentAlignment = Alignment.Center) {
                            // Waits while the songs load, as the desktop's.
                            PillButton(if (picks == null) "Finding songs…" else "Refresh") {
                                if (recommended != null) recommendRefresh++
                            }
                        }
                    }
                }
                // The rest would not load: says so, rather than the list
                // just ending as if that were all of it.
                if (moreStuck && shown.continuation != null && !loadingMore) {
                    item(contentType = "more failed") {
                        Column(
                            Modifier.fillMaxWidth().padding(24.dp),
                            horizontalAlignment = Alignment.CenterHorizontally,
                        ) {
                            Dim(if (online) "Couldn't load the rest." else "You're offline. The rest loads once you're back.", 14.sp, lines = 2)
                            Spacer(Modifier.height(12.dp))
                            PillButton("Try again") {
                                moreFailures = 0
                                moreAttempt++
                            }
                        }
                    }
                }
            }
            val searched = if (findable) listed.getOrNull(tracks) else null
            SideEffect {
                find.songs = searched
                find.hint = if (header?.label in ALBUM_LABELS) "Search in album" else "Search in playlist"
                find.rows = { songs, tapped ->
                    shelf(songs, tapped, playlistId = sortedPlaylist, spotifyId = spotifyId, spotifySongs = spotifySongs)
                }
            }
            if (discardAsk) {
                ConfirmDialog(
                    title = "Discard the new order?",
                    text = "The songs you moved go back where they were.",
                    confirm = "Discard",
                    danger = true,
                    onDismiss = { discardAsk = false },
                    onConfirm = {
                        discardAsk = false
                        ordering = null
                    },
                )
            }
            // A row swiped left on the user's own playlist: asked first.
            removing?.let { item ->
                ConfirmDialog(
                    title = "Remove from playlist?",
                    text = "${item.title} will be taken out of ${header?.title?.takeIf { it.isNotEmpty() } ?: "this playlist"}.",
                    confirm = "Remove",
                    onDismiss = { removing = null },
                    onConfirm = {
                        removing = null
                        val id = playlistId ?: return@ConfirmDialog
                        scope.launch {
                            try {
                                val told = withContext(Dispatchers.IO) { actions.removeFromPlaylist(id, item) }
                                // Gone from the page at once, that copy only.
                                page = page?.let { p ->
                                    p.copy(shelves = p.shelves.map { s ->
                                        s.copy(items = s.items.filterNot { it.setVideoId == item.setVideoId && it.videoId == item.videoId })
                                    })
                                }
                                if (told.isNotEmpty()) actions.notify(told)
                            } catch (e: Exception) {
                                actions.notify(e.message ?: "Couldn't take that out of the playlist")
                            }
                        }
                    },
                )
            }
            val slim = isSlim(pageId)
            PageRows(
                edit, pin, slim,
                behind = { if (slim) SlimGround(shown.header?.thumb.orEmpty()) },
                over = {
                    // Edit order: the song being dragged, over the list, and the bar.
                    edit?.let { e ->
                        OrderLifted(e)
                        OrderBar(
                            e,
                            bottom = LocalUnderPlayer.current,
                            modifier = Modifier.align(Alignment.BottomCenter),
                            onDiscard = { ordering = null },
                            onSave = { saveOrder(e) },
                        )
                    }
                    if (shown.header != null) PinnedBar(pin)
                },
                rows = rows,
            )
        }
    }
    if (drawn == null) return
    // Pulled down from the top, a page without a header (Home, Explore and
    // such, whose content changes) loads again from YouTube Music, not from
    // what was kept, as its app's Home does. What it showed stays up until
    // the new one is in. An artist's, album's or playlist's page only
    // stretches (see `RubberOverscroll`).
    var refreshing by remember(key) { mutableStateOf(false) }
    val refreshScope = rememberCoroutineScope()
    val pull = rememberPullToRefreshState()
    // Where the list starts on the screen, for the bar's edge.
    var listTop by remember { mutableFloatStateOf(0f) }
    val barFade = with(LocalDensity.current) { 48.dp.toPx() }
    val edit = drawn.edit
    // One list for the page's whole life, loading and loaded: one made anew as
    // the page came in let go of the finger and stopped its scroll dead.
    Box(
        Modifier.fillMaxSize().pullToRefresh(refreshing, pull, enabled = shown != null && shown.header == null) {
            refreshing = true
            refreshScope.launch {
                try {
                    page = load {}.also { PageCache.loaded(key, it) }
                } catch (e: kotlinx.coroutines.CancellationException) {
                    throw e
                } catch (e: Exception) {
                    actions.notify("Couldn't load this page again")
                } finally {
                    refreshing = false
                }
            }
        },
    ) {
        drawn.behind()
        LazyColumn(
            Modifier.fillMaxSize().orderDrag(edit, state)
                .onGloballyPositioned { c -> listTop = c.positionInRoot().y }
                .fadeUnder(
                    edge = { (drawn.pin?.barBottom ?: 0f) - listTop },
                    // Whole at the top under a slim header, whose title is always in the bar.
                    amount = {
                        val pin = drawn.pin
                        if (pin == null) 0f
                        else if (drawn.slim) (if (state.firstVisibleItemIndex > 0) 1f else state.firstVisibleItemScrollOffset / barFade)
                        else if (pin.barBottom > 0f) (pin.barBottom + barFade - pin.titleBottom) / barFade else 0f
                    },
                ),
            state = state,
            userScrollEnabled = (edit == null || edit.drag.from < 0) && !QuickAccess.holding,
            // Room under the last song for Edit order's bar.
            contentPadding = PaddingValues(bottom = (if (edit != null) 96.dp else 24.dp) + LocalUnderPlayer.current),
            content = drawn.rows,
        )
        PullToRefreshDefaults.Indicator(
            state = pull,
            isRefreshing = refreshing,
            modifier = Modifier.align(Alignment.TopCenter).let {
                val pinned = LocalPinnedHeight.current
                if (pinned > 0.dp) it.padding(top = pinned) else it.statusBarsPadding()
            },
            containerColor = Tonearm.raised,
            color = Tonearm.text,
        )
        drawn.over(this)
    }
}

@Composable
fun Loading(modifier: Modifier = Modifier.fillMaxSize()) {
    Box(modifier.fillMaxWidth(), contentAlignment = Alignment.Center) {
        CircularProgressIndicator(color = Tonearm.accent, strokeWidth = 2.dp, modifier = Modifier.size(28.dp))
    }
}

/** The Tonearm logo's five bars (as `logo_tonearm`), each breathing a little
 *  after the one before it, so a wave runs along them: a loader for a black
 *  page, such as fullscreen video before its picture is drawn. */
@Composable
fun LogoLoader(modifier: Modifier = Modifier, width: Dp = 56.dp) {
    val phase by rememberInfiniteTransition(label = "logo loader").animateFloat(
        0f, 1f,
        infiniteRepeatable(tween(1400, easing = LinearEasing)),
        label = "phase",
    )
    // The logo's own units: bars 8 wide, 12 apart, 56 across, 64 tall.
    val rest = floatArrayOf(12f, 30f, 48f, 30f, 12f)
    Canvas(modifier.size(width, width * 64f / 56f)) {
        val unit = size.width / 56f
        for (i in rest.indices) {
            val wave = 0.5f + 0.5f * kotlin.math.sin(2f * Math.PI.toFloat() * (phase - i * 0.12f))
            val height = rest[i] * (0.7f + 0.5f * wave) * unit
            drawRoundRect(
                Color.White,
                topLeft = Offset(i * 12f * unit, (size.height - height) / 2f),
                size = androidx.compose.ui.geometry.Size(8f * unit, height),
                cornerRadius = androidx.compose.ui.geometry.CornerRadius(4f * unit),
            )
        }
    }
}

@Composable
fun LoadFailed(message: String, onDownloads: () -> Unit, modifier: Modifier = Modifier.fillMaxSize(), onRetry: () -> Unit) {
    val online = Connection.online
    val said = remember(message, online) { uniffi.tonearm_android.cannotLoad(message, online) }
    Column(
        modifier.padding(32.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.Center,
    ) {
        Title(said.title, size = 20.sp, weight = FontWeight.Bold)
        Spacer(Modifier.height(8.dp))
        Text(
            said.line, color = Tonearm.dim, fontFamily = Tonearm.font, fontSize = 15.sp, lineHeight = 21.sp,
            textAlign = TextAlign.Center, maxLines = 5, overflow = TextOverflow.Ellipsis,
        )
        Spacer(Modifier.height(20.dp))
        Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
            if (said.downloads) PillButton("Downloads", primary = true, onClick = onDownloads)
            PillButton("Try again", onClick = onRetry)
        }
    }
}

/** What couldn't load, said where it would have been in a sheet, a card or
 *  a part of a page, with Try again. */
@Composable
internal fun FailedNote(message: String, modifier: Modifier = Modifier, onRetry: () -> Unit) {
    Column(
        modifier.fillMaxWidth().padding(horizontal = 32.dp, vertical = 16.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(14.dp, Alignment.CenterVertically),
    ) {
        Text(
            message, color = Tonearm.dim, fontFamily = Tonearm.font, fontSize = 15.sp, lineHeight = 21.sp,
            textAlign = TextAlign.Center, maxLines = 4, overflow = TextOverflow.Ellipsis,
        )
        PillButton("Try again", onClick = onRetry)
    }
}

/** How many times the next shelves are tried before Try again shows: the
 *  shared core's rule, as the desktop's. */
private val MORE_RETRIES = uniffi.tonearm_android.moreRetries().toInt()

/**
 * The shelves loaded so far with the next ones after them. A list that
 * goes on, as the next hundred songs of a long playlist, joins the list
 * above it rather than starting another, so it is one list to play from.
 */
internal fun joined(shelves: List<Shelf>, next: List<Shelf>): List<Shelf> {
    val last = shelves.lastOrNull()
    val first = next.firstOrNull()
    if (last == null || first == null) return shelves + next
    val continues = first.title.isEmpty() && first.layout == ShelfLayout.LIST && last.layout == ShelfLayout.LIST
    return if (continues) {
        shelves.dropLast(1) + last.copy(items = last.items + first.items) + next.drop(1)
    } else {
        shelves + next
    }
}

@Composable
fun Message(text: String) {
    Box(Modifier.fillMaxSize().padding(32.dp), contentAlignment = Alignment.Center) {
        Dim(text, 15.sp, lines = 6)
    }
}

/** A white button floating over the end of a list, as YouTube Music's
 *  "+ New": a plus and `label`. `compact` (while the list scrolls down), it
 *  folds to a round plus. The desktop's FloatingButton is the same. */
@Composable
fun FloatingButton(label: String, compact: Boolean, modifier: Modifier = Modifier, onClick: () -> Unit) {
    Row(
        modifier.height(48.dp).clip(Tonearm.iconShape).background(Tonearm.text)
            .clickable(onClick = onClick).padding(horizontal = 16.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Canvas(Modifier.size(16.dp)) {
            val width = 2.dp.toPx()
            drawLine(Tonearm.bg, Offset(0f, center.y), Offset(size.width, center.y), width, StrokeCap.Round)
            drawLine(Tonearm.bg, Offset(center.x, 0f), Offset(center.x, size.height), width, StrokeCap.Round)
        }
        AnimatedVisibility(
            !compact,
            enter = expandHorizontally(tween(200)) + fadeIn(tween(200)),
            exit = shrinkHorizontally(tween(200)) + fadeOut(tween(120)),
        ) {
            Title(label, size = 15.sp, weight = FontWeight.Bold, color = Tonearm.bg,
                modifier = Modifier.padding(start = 10.dp, end = 4.dp))
        }
    }
}

/** A small sound wave, as five bars, for a transition set by hand: the
 *  desktop's WaveIcon. */
@Composable
private fun WaveMark(color: Color) {
    Canvas(Modifier.size(13.dp, 14.dp)) {
        val bar = 1.5.dp.toPx()
        listOf(0.45f, 0.8f, 1f, 0.65f, 0.4f).forEachIndexed { i, h ->
            val x = i * 2.75.dp.toPx() + bar / 2
            val half = size.height * h / 2
            drawLine(color, Offset(x, size.height / 2 - half), Offset(x, size.height / 2 + half), bar, StrokeCap.Round)
        }
    }
}

/**
 * A text field's own text, kept in step with `value`: what is typed goes
 * to `onChange`, and a value changed from outside (cleared, filled in)
 * comes into the field. What was typed comes back as `value` a moment later,
 * when more may have been typed: that is never put back over it.
 */
@Composable
internal fun rememberFieldText(value: String, onChange: (String) -> Unit): androidx.compose.foundation.text.input.TextFieldState {
    val state = rememberTextFieldState(value)
    val changed by rememberUpdatedState(onChange)
    val latest by rememberUpdatedState(value)
    // Typed and sent on, but not yet back as `value`.
    val sent = remember(state) { ArrayDeque<String>() }
    LaunchedEffect(state) {
        snapshotFlow { state.text.toString() }.collect {
            if (it != (sent.lastOrNull() ?: latest)) {
                sent.addLast(it)
                changed(it)
                // Taken by the next frame, unless some of it was refused, a
                // letter in a code say: that goes from the field too.
                repeat(2) { withFrameNanos {} }
                if (latest != it && state.text.toString() == it) {
                    sent.clear()
                    state.setTextAndPlaceCursorAtEnd(latest)
                }
            }
        }
    }
    LaunchedEffect(value) {
        val back = sent.indexOf(value)
        if (back >= 0) {
            repeat(back + 1) { sent.removeFirst() }
        } else {
            sent.clear()
            if (state.text.toString() != value) state.setTextAndPlaceCursorAtEnd(value)
        }
    }
    return state
}

/** Parts one thing from the next on a line, as a title and its artist are. */
@Composable
fun Bullet(size: androidx.compose.ui.unit.TextUnit) {
    Spacer(Modifier.width(6.dp))
    Dim("\u2022", size)
    Spacer(Modifier.width(6.dp))
}

/** How tall what a rolling character shows through is, in font sizes: its
 *  line of text and no more, as `RollBand` on Windows. */
private const val ROLL_BAND = 1.1f

/** Clears what is above and under the line of text, softly at the edges. */
private fun Modifier.rollBand(font: androidx.compose.ui.unit.TextUnit) = this
    .graphicsLayer { compositingStrategy = CompositingStrategy.Offscreen }
    .drawWithContent {
        drawContent()
        val tall = ROLL_BAND * font.toPx() / size.height
        val from = 0.5f - tall / 2
        val soft = tall * 0.16f
        drawRect(
            Brush.verticalGradient(
                from.coerceIn(0f, 1f) to Color.Transparent,
                (from + soft).coerceIn(0f, 1f) to Color.Black,
                (from + tall - soft).coerceIn(0f, 1f) to Color.Black,
                (from + tall).coerceIn(0f, 1f) to Color.Transparent,
            ),
            blendMode = androidx.compose.ui.graphics.BlendMode.DstIn,
        )
    }

/** Text whose characters roll up or down to their new ones as it changes,
 *  as a counter's digits turn. Counted from the right, so the units stay
 *  the units when a number gains a digit. */
@Composable
fun RollingText(text: String, color: Color, size: androidx.compose.ui.unit.TextUnit, weight: FontWeight) {
    val step = with(LocalDensity.current) { (ROLL_BAND * size.toPx()).toInt() }
    Row(Modifier.rollBand(size)) {
        val chars = text.toList()
        chars.forEachIndexed { index, char ->
            androidx.compose.runtime.key(chars.size - index) {
                AnimatedContent(
                    targetState = char,
                    transitionSpec = {
                        val up = targetState > initialState
                        val roll = tween<androidx.compose.ui.unit.IntOffset>(260, easing = FastOutSlowInEasing)
                        val fade = tween<Float>(200)
                        (slideInVertically(roll) { if (up) step else -step } + fadeIn(fade)) togetherWith
                            (slideOutVertically(roll) { if (up) -step else step } + fadeOut(fade)) using
                            SizeTransform(clip = true)
                    },
                    label = "roll",
                ) { shown ->
                    Text(shown.toString(), color = color, fontFamily = Tonearm.font, fontSize = size, fontWeight = weight, maxLines = 1)
                }
            }
        }
    }
}

/** A number whose digits turn as an odometer's do. Each wheel eases to
 *  where the number puts it, and shows at most one turn of a long way:
 *  a jump of many steps rolls its last ten and settles, never a blur.
 *  Every digit is as wide as the widest, so what follows holds still. */
@Composable
fun Odometer(value: Float, decimals: Int, color: Color, size: androidx.compose.ui.unit.TextUnit, weight: FontWeight) {
    val style = androidx.compose.ui.text.TextStyle(
        color = color,
        fontFamily = Tonearm.font,
        fontSize = size,
        fontWeight = weight,
    )
    // In steps of the last digit: 120.4 is 1204 tenths.
    val steps = kotlin.math.round(value * 10f.pow(decimals)).toLong()
    val whole = maxOf(1, value.toInt().toString().length)
    Row {
        for (place in whole - 1 downTo -decimals) {
            if (place == -1) Text(".", style = style)
            var turns = steps
            repeat(place + decimals) { turns /= 10 }
            // A new digit in front gets a wheel of its own.
            androidx.compose.runtime.key(place) { OdometerWheel(turns, style) }
        }
    }
}

/** One wheel of an [Odometer], at `turns` steps: its digit is the last. */
@Composable
private fun OdometerWheel(turns: Long, style: androidx.compose.ui.text.TextStyle) {
    val target = turns.toFloat()
    val eased by animateFloatAsState(target, tween(450, easing = androidx.compose.animation.core.CubicBezierEasing(0.33f, 1f, 0.68f, 1f)), label = "wheel")
    // Read while drawing, so only the wheel's layer redraws.
    val pos = { eased.coerceIn(target - 10f, target + 10f) }
    val digit = { (kotlin.math.floor(pos()).toLong() % 10 + 10) % 10 }
    val along = { pos() - kotlin.math.floor(pos()) }
    Box(Modifier.rollBand(style.fontSize).clipToBounds()) {
        Text("0", style = style, modifier = Modifier.graphicsLayer { alpha = 0f })
        val face = Modifier.matchParentSize()
        Text("${digit()}", style = style, modifier = face.graphicsLayer { translationY = -along() * ROLL_BAND * style.fontSize.toPx() }.wrapContentWidth(unbounded = true))
        Text("${(digit() + 1) % 10}", style = style, modifier = face.graphicsLayer { translationY = (1f - along()) * ROLL_BAND * style.fontSize.toPx() }.wrapContentWidth(unbounded = true))
    }
}
