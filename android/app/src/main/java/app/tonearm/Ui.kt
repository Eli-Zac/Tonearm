package app.tonearm

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.ui.draw.rotate
import androidx.compose.foundation.gestures.snapping.SnapPosition
import androidx.compose.foundation.gestures.snapping.rememberSnapFlingBehavior
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.foundation.clickable
import androidx.compose.animation.core.FastOutSlowInEasing
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.tween
import androidx.compose.animation.core.LinearEasing
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.infiniteRepeatable
import androidx.compose.animation.core.rememberInfiniteTransition
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.graphics.drawscope.rotate
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Text
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.blur
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.RectangleShape
import androidx.compose.ui.graphics.Shape
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.TextUnit
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import coil3.compose.AsyncImage
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.interaction.collectIsPressedAsState
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.expandHorizontally
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.shrinkHorizontally
import androidx.compose.ui.graphics.StrokeCap
import uniffi.tonearm_android.Header
import uniffi.tonearm_android.SongVote
import uniffi.tonearm_android.VoteMine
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
    /** Opens an album, artist or playlist page. */
    fun open(id: String, params: String?, title: String)
    /** A song in a list: plays the list from it. */
    fun playList(items: List<Item>, index: Int)
    /** A song on a playlist page, retaining that playlist as queue source. */
    fun playListFromPlaylist(items: List<Item>, index: Int, playlistId: String) = playList(items, index)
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
    /** A song row swiped right: into the queue, after the songs queued
     *  by hand. */
    fun addToQueue(item: Item) {}
    /** A song row swiped left on one of the user's playlists, and the
     *  question answered yes: takes that copy out. Blocks; says what to
     *  tell the user. */
    fun removeFromPlaylist(playlistId: String, item: Item): String = ""
    /** A page's own menu, from its dots, saying whether its artist is
     *  followed so the menu offers Follow or Unfollow to match. */
    fun pageMenu(item: Item, followed: Boolean) = menu(item)
    /** The video id playing, to mark its row. */
    val playing: String?
    /** Whether that song is playing now rather than paused, so its play
     *  button's bars move. */
    val playingNow: Boolean get() = false
    /** Pauses the song playing, or plays it on: a play button on what is
     *  already playing, as the desktop's. */
    fun togglePlay() {}
    /** An album's moving cover as a local file, when it has one and
     *  Settings shows moving covers. Blocks. */
    fun albumMotion(album: String, artist: String, firstSong: String): String? = null
    /** Saves an album or playlist to the library, or takes it out. */
    fun setSaved(playlistId: String, save: Boolean, title: String) {}
    /** Reads or changes a playlist's persistent mix mode. */
    fun playlistMixEnabled(playlistId: String): Boolean = false
    fun setPlaylistMix(playlistId: String, on: Boolean, onComplete: () -> Unit = {}) = onComplete()
    /** Tempo, key and transition labels for the songs of a mixed playlist. */
    fun mixRows(playlistId: String, songs: List<Item>): List<MixRow> = emptyList()
    /** Opens the editor for the transition from one song into the next. */
    fun editMix(from: Item, to: Item) {}
    /** Follows an artist, or stops. */
    fun follow(channelId: String, follow: Boolean, name: String) {}
    /** Tells the user something, in a toast. */
    fun notify(text: String) {}
    /** "Recommended" under a playlist of the user's own, as the desktop's:
     *  songs like `songs` (video ids), none of them nor `shown`. Blocks. */
    fun recommended(songs: List<String>, shown: List<String>): List<Item> = emptyList()
    /** Adds a song to one of the user's playlists. Blocks; throws when it
     *  doesn't go in. */
    fun addToPlaylistNow(playlistId: String, videoId: String) {}
    /** Saves songs on the phone, to play offline. */
    fun download(items: List<Item>) {}
    /** Saves every song of an album or playlist, fetched first. */
    fun downloadCollection(item: Item) {}
    /** Deletes these songs' downloads. */
    fun removeDownloads(videoIds: List<String>) {}
    /** An album, artist or playlist page was opened from a card or row:
     *  the history remembers it for the profile. */
    fun opened(item: Item) {}
    /** Up (`up` true) or down on a collaborative playlist's song. Blocks;
     *  gives the vote as it now stands, throws when it isn't taken. */
    fun vote(vote: SongVote, up: Boolean): SongVote = vote
    /** The vote as it shows at once when pressed. */
    fun votePressed(vote: SongVote, up: Boolean): SongVote = vote
    /** A collaborative playlist's member avatars: its Collaborate sheet. */
    fun collaborate(playlistId: String, title: String) {}
    /** The menu of the user's own playlist's page, with Edit playlist. */
    fun ownMenu(item: Item, header: Header) = menu(item)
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
fun Title(text: String, size: TextUnit = 16.sp, color: Color = Tonearm.text, weight: FontWeight = FontWeight.SemiBold, lines: Int = 1, modifier: Modifier = Modifier) {
    Text(text, modifier = modifier, color = color, fontFamily = Tonearm.font, fontWeight = weight,
        fontSize = size, maxLines = lines, overflow = TextOverflow.Ellipsis, lineHeight = size * 1.25f)
}

@Composable
fun Dim(text: String, size: TextUnit = 14.sp, lines: Int = 1, modifier: Modifier = Modifier) {
    Text(text, modifier = modifier, color = Tonearm.dim, fontFamily = Tonearm.font, fontSize = size,
        maxLines = lines, overflow = TextOverflow.Ellipsis, lineHeight = size * 1.3f)
}

@Composable
fun Art(url: String?, size: Dp, shape: Shape = RoundedCornerShape(8.dp), modifier: Modifier = Modifier, width: Dp = size) {
    // A bone sweeps where the cover is coming, as the desktop's
    // `ArtPending`; one that never comes stops it after a while, so an
    // idle screen stays idle.
    val model = url?.ifEmpty { null }
    var loading by remember(model) { mutableStateOf(model != null) }
    LaunchedEffect(model) {
        kotlinx.coroutines.delay(8000)
        loading = false
    }
    Box(modifier.size(width, size).clip(shape).background(Tonearm.raised)) {
        if (loading) Bone(Modifier.matchParentSize(), androidx.compose.ui.graphics.RectangleShape)
        AsyncImage(
            model = model,
            contentDescription = null,
            contentScale = ContentScale.Crop,
            onState = {
                if (it is coil3.compose.AsyncImagePainter.State.Success || it is coil3.compose.AsyncImagePainter.State.Error) {
                    loading = false
                }
            },
            modifier = Modifier.matchParentSize(),
        )
    }
}

/** What a row says under its title: the artist and album for a song,
 *  YouTube Music's own line for the rest. On the All search tab it starts
 *  with what kind of thing it is, unless the line says so already. */
fun Item.line(showAlbum: Boolean = true): String {
    val base = if (wide) {
        // A video in search results: who put it up and how many have
        // watched it, as YouTube Music says. Its length is at the right.
        subtitle.split(" • ").filterNot { it.matches(Regex("\\d+(:\\d\\d)+")) }.joinToString(" • ")
    } else if (kind == ItemKind.SONG && artist.isNotEmpty()) {
        listOf(artist, if (showAlbum) album else "").filter { it.isNotEmpty() }.joinToString(" • ")
    } else {
        subtitle
    }
    return when {
        label.isEmpty() || base.substringBefore(" • ") == label -> base
        base.isEmpty() -> label
        else -> "$label • $base"
    }
}

fun Item.round(): Boolean = kind == ItemKind.ARTIST

// ------------------------------------------------------------------ rows

@OptIn(ExperimentalFoundationApi::class)
@Composable
fun ItemRow(
    item: Item, playing: Boolean, onClick: () -> Unit, onPlay: (() -> Unit)? = null, rank: Int = 0, showAlbum: Boolean = true,
    /** On a collaborative playlist with voting on: casts votes. */
    voting: Actions? = null,
) {
    Row(
        Modifier
            .fillMaxWidth()
            .combinedClickable(onClick = onClick, onLongClick = onPlay)
            .padding(horizontal = 16.dp, vertical = 7.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        if (rank > 0) Rank(rank, item.trend, playing)
        // A video in search results keeps its own 16:9 shape.
        Art(item.thumb, 50.dp, if (item.round()) CircleShape else RoundedCornerShape(8.dp),
            width = if (item.wide) 89.dp else 50.dp)
        Column(Modifier.weight(1f).padding(start = 14.dp)) {
            Title(item.title, color = if (playing) Tonearm.accent else Tonearm.text)
            Row(verticalAlignment = Alignment.CenterVertically) {
                // On a collaborative playlist: who added it, as YouTube
                // Music's small avatar before the line.
                item.addedBy.firstOrNull()?.let {
                    Art(it, 16.dp, CircleShape, Modifier.padding(end = 6.dp))
                }
                if (item.explicit) Explicit()
                Dim(item.line(showAlbum))
            }
        }
        // A song's download slot, kept whether or not it is saved, as the
        // desktop's rows: saved, downloading, or empty.
        item.videoId?.let { DownloadMark(it) }
        val vote = item.vote
        if (vote != null && voting != null) {
            VoteArrows(vote, voting)
        } else if (item.duration.isNotEmpty()) {
            Dim(item.duration, 13.sp, modifier = Modifier.padding(start = 8.dp))
        }
    }
}

/**
 * A collaborative playlist song's vote, as YouTube Music's: an up arrow,
 * the count, a down arrow; the one cast is filled. A press shows at once
 * and is put back if YouTube Music doesn't take it.
 */
@Composable
private fun VoteArrows(given: SongVote, actions: Actions) {
    var vote by remember(given) { mutableStateOf(given) }
    val scope = rememberCoroutineScope()
    fun press(up: Boolean) {
        val before = vote
        vote = actions.votePressed(before, up)
        scope.launch {
            try {
                withContext(Dispatchers.IO) { actions.vote(before, up) }
            } catch (e: kotlinx.coroutines.CancellationException) {
                throw e
            } catch (e: Exception) {
                vote = before
                actions.notify(e.message ?: "Couldn't vote")
            }
        }
    }
    Row(Modifier.padding(start = 4.dp), verticalAlignment = Alignment.CenterVertically) {
        VoteArrow(up = true, cast = vote.mine == VoteMine.UP) { press(true) }
        Text(
            vote.votes.toString(), modifier = Modifier.widthIn(min = 18.dp), color = Tonearm.text,
            fontFamily = Tonearm.font, fontSize = 13.sp, textAlign = TextAlign.Center, maxLines = 1,
        )
        VoteArrow(up = false, cast = vote.mine == VoteMine.DOWN) { press(false) }
    }
}

@Composable
private fun VoteArrow(up: Boolean, cast: Boolean, onClick: () -> Unit) {
    Box(
        Modifier.size(36.dp).clip(CircleShape).clickable(onClick = onClick),
        contentAlignment = Alignment.Center,
    ) {
        Canvas(Modifier.size(14.dp, 14.dp)) {
            // A fat arrow: a head and a stem.
            val w = size.width
            val h = size.height
            val path = Path().apply {
                if (up) {
                    moveTo(w / 2, 0f); lineTo(w, h * 0.55f); lineTo(w * 0.7f, h * 0.55f)
                    lineTo(w * 0.7f, h); lineTo(w * 0.3f, h); lineTo(w * 0.3f, h * 0.55f); lineTo(0f, h * 0.55f)
                } else {
                    moveTo(w / 2, h); lineTo(w, h * 0.45f); lineTo(w * 0.7f, h * 0.45f)
                    lineTo(w * 0.7f, 0f); lineTo(w * 0.3f, 0f); lineTo(w * 0.3f, h * 0.45f); lineTo(0f, h * 0.45f)
                }
                close()
            }
            if (cast) {
                drawPath(path, Tonearm.text)
            } else {
                drawPath(path, Color(0xB3FFFFFF), style = androidx.compose.ui.graphics.drawscope.Stroke(1.4.dp.toPx(),
                    join = androidx.compose.ui.graphics.StrokeJoin.Round))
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
            Box(Modifier.width(14.dp), contentAlignment = Alignment.CenterStart) {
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
        Text(
            rank.toString(), modifier = Modifier.weight(1f), color = if (playing) Tonearm.accent else Tonearm.dim,
            fontFamily = Tonearm.font, fontSize = 16.sp, textAlign = TextAlign.Center, maxLines = 1,
        )
    }
    Spacer(Modifier.width(12.dp))
}

/** The small "E" before an explicit song's artist. */
@Composable
fun Explicit() {
    Box(
        Modifier.padding(end = 6.dp).size(14.dp).clip(RoundedCornerShape(3.dp)).background(Tonearm.faint),
        contentAlignment = Alignment.Center,
    ) {
        Text("E", color = Tonearm.bg, fontFamily = Tonearm.font, fontWeight = FontWeight.Bold, fontSize = 9.sp, lineHeight = 9.sp)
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
        Modifier
            .fillMaxWidth()
            .combinedClickable(onClick = onClick, onLongClick = onMenu)
            .padding(start = 16.dp, top = 8.dp, bottom = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Art(item.thumb, 56.dp, if (item.round()) CircleShape else RoundedCornerShape(6.dp))
        Column(Modifier.weight(1f).padding(start = 14.dp)) {
            Title(item.title, color = if (playing) Tonearm.accent else Tonearm.text)
            Row(verticalAlignment = Alignment.CenterVertically) {
                if (item.explicit) Explicit()
                Dim(item.line())
            }
        }
        Box(
            Modifier.size(44.dp).clip(CircleShape).clickable(onClick = onMenu),
            contentAlignment = Alignment.Center,
        ) {
            // The three dots stood upright, as YouTube Music's ⋮. Only the
            // filled icon font has them.
            Icon(Icons.dots, size = 20.sp, color = Tonearm.dim, filled = true, modifier = Modifier.rotate(90f))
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
        Modifier.size(size).clip(RoundedCornerShape(Tonearm.panel)).background(Tonearm.raised)
            .combinedClickable(onClick = { actions.tap(item) }, onLongClick = { actions.menu(item) }),
    ) {
        AsyncImage(
            model = item.thumb.ifEmpty { null },
            contentDescription = null,
            contentScale = ContentScale.Crop,
            modifier = Modifier.fillMaxSize(),
        )
        // The words stay readable over any art.
        Box(
            Modifier.fillMaxWidth().fillMaxHeight(0.5f)
                .background(Brush.verticalGradient(listOf(Color(0xB3000000), Color.Transparent))),
        )
        Column(Modifier.padding(horizontal = 20.dp, vertical = 18.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Title(item.title, size = 18.sp, weight = FontWeight.Bold, modifier = Modifier.weight(1f, fill = false))
                if (!song) Icon(Icons.right, size = 16.sp, modifier = Modifier.padding(start = 6.dp))
            }
            Spacer(Modifier.height(2.dp))
            Text(
                item.line(), color = Color(0xD9FFFFFF), fontFamily = Tonearm.font, fontSize = 15.sp,
                maxLines = 2, overflow = TextOverflow.Ellipsis, lineHeight = 20.sp,
            )
        }
        if (!song) {
            Box(
                Modifier.align(Alignment.BottomEnd).padding(14.dp).size(48.dp).clip(CircleShape)
                    .background(Color(0xCC08080A)).clickable { actions.playItem(item) },
                contentAlignment = Alignment.Center,
            ) {
                Icon(Icons.play, size = 22.sp, filled = true)
            }
        }
    }
}

@Composable
fun ItemCard(item: Item, width: Dp, wide: Boolean, actions: Actions) {
    val shape = if (item.round()) CircleShape else RoundedCornerShape(Tonearm.radius)
    val artHeight = if (wide) width * 9f / 16f else width
    Column(
        Modifier.width(width).combinedClickable(
            onClick = { actions.tap(item) },
            // Its menu, on a long press, as the desktop's right click.
            onLongClick = { actions.menu(item) },
        ),
    ) {
        Box {
            AsyncImage(
                model = item.thumb.ifEmpty { null },
                contentDescription = null,
                contentScale = ContentScale.Crop,
                modifier = Modifier.width(width).height(artHeight).clip(shape).background(Tonearm.raised),
            )
            // Albums, playlists and mixes play from the card, as on desktop.
            if (item.videoId == null && !item.round()) {
                Box(
                    Modifier
                        .align(Alignment.BottomEnd)
                        .padding(8.dp)
                        .size(36.dp)
                        .clip(CircleShape)
                        .background(Color(0xCC08080A))
                        .clickable { actions.playItem(item) },
                    contentAlignment = Alignment.Center,
                ) {
                    Icon(Icons.play, size = 18.sp, filled = true)
                }
            }
        }
        Spacer(Modifier.height(8.dp))
        // One line, cut short: a shelf is as tall as its tallest card on
        // screen, so a title wrapping to two would make it jump as that
        // card scrolled into view.
        Title(item.title, size = 14.sp, lines = 1,
            modifier = if (item.round()) Modifier.fillMaxWidth() else Modifier)
        Dim(item.line(), 13.sp, lines = 1)
    }
}

// ---------------------------------------------------------------- shelves

fun LazyListScope.shelf(
    shelf: Shelf,
    actions: Actions,
    onAlbum: Boolean = false,
    mixing: Boolean = false,
    mixRows: Map<String, MixRow> = emptyMap(),
    playlistId: String? = null,
    mixItems: Map<String, Item> = emptyMap(),
    /** The page's id, when it is a Spotify playlist. */
    spotifyId: String? = null,
    /** One of the user's own playlists: a song row swiped left asks to
     *  take it out. */
    onRemove: ((Item) -> Unit)? = null,
) {
    if (shelf.title.isNotEmpty()) {
        item(contentType = "title") {
            Row(
                Modifier.fillMaxWidth().padding(start = 16.dp, end = 8.dp, top = 22.dp, bottom = 10.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Title(shelf.title, size = 20.sp, weight = FontWeight.Bold, modifier = Modifier.weight(1f))
                // Rows of songs to play, as "Song mixes": an outlined "Play
                // all" plays them in order, as YouTube Music's.
                if (shelf.layout == ShelfLayout.GRID && shelf.moreId == null && shelf.items.any { it.videoId != null }) {
                    Box(
                        Modifier.padding(end = 8.dp).height(34.dp).clip(RoundedCornerShape(Tonearm.button))
                            .border(1.dp, Color(0x40FFFFFF), RoundedCornerShape(Tonearm.button))
                            .clickable { actions.playList(shelf.items.filter { it.videoId != null }, 0) }
                            .padding(horizontal = 14.dp),
                        contentAlignment = Alignment.Center,
                    ) {
                        Title("Play all", size = 14.sp)
                    }
                }
                // A quiet "Show all" on the right, as the desktop's shelf titles.
                shelf.moreId?.let { id ->
                    Box(
                        Modifier.height(28.dp).clip(RoundedCornerShape(Tonearm.button))
                            .clickable { actions.open(id, shelf.moreParams, shelf.title) }
                            .padding(horizontal = 8.dp),
                        contentAlignment = Alignment.Center,
                    ) {
                        Title("Show all", size = 14.sp, color = Tonearm.dim)
                    }
                }
            }
        }
    }
    when (shelf.layout) {
        // Search's pick, as the desktop's: a card of its own.
        ShelfLayout.LIST if shelf.title == "Top result" && shelf.items.size == 1 -> item(contentType = "top") {
            val item = shelf.items[0]
            val playing = item.videoId != null && item.videoId == actions.playing
            TopResultCard(
                item,
                playing = playing,
                onClick = { if (item.videoId != null) actions.playList(shelf.items, 0) else actions.tap(item) },
                onPlay = { if (playing) actions.togglePlay() else actions.playItem(item) },
                onMenu = { actions.menu(item) },
                running = playing && actions.playingNow,
            )
        }
        ShelfLayout.LIST -> itemsIndexed(shelf.items, contentType = { _, _ -> "row" }) { i, item ->
            Column {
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
                        if (spotifyId != null) {
                            actions.spotifyPlay(spotifyId, i, false)
                        } else if (item.videoId != null) {
                            if (playlistId != null) actions.playListFromPlaylist(shelf.items, i, playlistId)
                            else actions.playList(shelf.items, i)
                        } else actions.tap(item)
                    },
                    // A long press: its menu.
                    onPlay = if (viewOnly) null else ({ actions.menu(item) }),
                    rank = if (shelf.ranked) i + 1 else 0,
                    // An album's own page needs no album name on every row.
                    showAlbum = !onAlbum,
                    voting = actions,
                )
                }
                if (mixing && item.videoId != null) {
                    MixRowLine(mixRows[item.videoId]) { row ->
                        row.toVideoId?.let { next ->
                            val from = mixItems[row.fromVideoId]
                            val to = mixItems[next]
                            if (from != null && to != null) actions.editMix(from, to)
                        }
                    }
                }
            }
        }
        // Pages to open and nothing to show for them, such as Explore's
        // "New releases", "Charts" and "Moods & genres": buttons, not
        // empty cards.
        ShelfLayout.CARDS if shelf.items.all { it.thumb.isEmpty() && it.videoId == null } -> item(contentType = "buttons") {
            LazyRow(
                contentPadding = PaddingValues(start = 16.dp, end = 16.dp, bottom = 4.dp),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                items(shelf.items) { item -> Chip(item.title) { actions.tap(item) } }
            }
        }
        ShelfLayout.CARDS, ShelfLayout.WIDE -> item(contentType = "cards") {
            val wide = shelf.layout == ShelfLayout.WIDE
            LazyRow(
                contentPadding = PaddingValues(horizontal = 16.dp),
                horizontalArrangement = Arrangement.spacedBy(14.dp),
            ) {
                items(shelf.items) { ItemCard(it, if (wide) 260.dp else 150.dp, wide, actions) }
            }
        }
        ShelfLayout.GRID -> item(contentType = "grid") {
            // Four songs to a column, columns side by side, as YouTube
            // Music's "Song mixes" and "Quick picks": each column nearly the
            // screen's width, the next one peeking in, and a fling settling
            // on a column's start.
            val state = rememberLazyListState()
            val column = LocalConfiguration.current.screenWidthDp.dp - 40.dp
            LazyRow(
                state = state,
                flingBehavior = rememberSnapFlingBehavior(state, SnapPosition.Start),
            ) {
                items(shelf.items.chunked(4)) { rows ->
                    Column(Modifier.width(column)) {
                        rows.forEach { item ->
                            GridRow(
                                item,
                                playing = item.videoId != null && item.videoId == actions.playing,
                                onClick = { actions.tap(item) },
                                onMenu = { actions.menu(item) },
                            )
                        }
                    }
                }
            }
        }
        ShelfLayout.FEATURE -> item(contentType = "feature") {
            // Big cards one after the other, the next peeking in, as
            // YouTube Music's "Your daily discover".
            val state = rememberLazyListState()
            val card = LocalConfiguration.current.screenWidthDp.dp - 56.dp
            LazyRow(
                state = state,
                flingBehavior = rememberSnapFlingBehavior(state, SnapPosition.Start),
                contentPadding = PaddingValues(horizontal = 16.dp),
                horizontalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                items(shelf.items) { FeatureCard(it, card, actions) }
            }
        }
    }
}

// ----------------------------------------------------------------- header

@Composable
fun PageHeader(
    header: Header,
    songs: List<Item>,
    actions: Actions,
    complete: Boolean = true,
    canMix: Boolean = false,
    mixing: Boolean? = false,
    onMixToggle: (Boolean) -> Unit = {},
    /** The page's id and params, as it was opened. */
    pageId: String? = null,
    pageParams: String? = null,
) {
    Column(Modifier.fillMaxWidth()) {
        // Every page's art fills the top, up under the status bar, fading
        // into the page with the title over it: an artist's wide banner,
        // or an album or playlist's square cover, whole.
        // An album's moving cover, where Apple Music has one and Settings
        // allows it, plays over the still once its first frame is drawn.
        val album = !header.banner && header.label in setOf("Album", "EP", "Single")
        var motion by remember(header.title, header.byline) { mutableStateOf<String?>(null) }
        if (album) {
            LaunchedEffect(header.title, header.byline) {
                motion = withContext(Dispatchers.IO) {
                    runCatching { actions.albumMotion(header.title, header.byline, songs.firstOrNull()?.title ?: "") }.getOrNull()
                }
            }
        }
        HeaderArt(header.thumb, header.banner, motion) {
            Title(header.title, size = if (header.banner) 40.sp else 32.sp, weight = FontWeight.ExtraBold, lines = 2,
                modifier = Modifier.align(Alignment.BottomStart).padding(horizontal = 16.dp))
        }
        Column(Modifier.padding(horizontal = 16.dp, vertical = 6.dp)) {
            // A collaborative playlist: its members' avatars where the
            // owner's name goes, opening Collaborate, as YouTube Music's.
            val members = header.members
            val collabId = header.playlistId
            if (members.isNotEmpty() && collabId != null) {
                MemberStack(members) { actions.collaborate(collabId, header.title) }
            } else if (header.byline.isNotEmpty()) {
                Title(
                    header.byline, size = 15.sp, weight = FontWeight.Medium,
                    modifier = Modifier.clickable(enabled = header.bylineId != null) {
                        header.bylineId?.let { actions.open(it, null, header.byline) }
                    },
                )
            }
            val meta = listOf(header.label, header.meta).filter { it.isNotEmpty() }.joinToString(" • ")
            if (meta.isNotEmpty()) Dim(meta, 13.sp, lines = 2, modifier = Modifier.padding(top = 2.dp))
        }
        // The desktop's row: the big round play button, then icons alone.
        // An artist's play button plays their shuffle, as YouTube Music's.
        // A Spotify playlist's play and shuffle match what they need, so
        // they are there before any song is matched.
        val spotify = pageId?.takeIf { it.startsWith("spotify:") }
        val play: (() -> Unit)? = when {
            spotify != null -> { { actions.spotifyPlay(spotify, null, false) } }
            header.shuffle != null && header.banner -> { { actions.playWatch(header.shuffle!!) } }
            // A Tonearm DJ mix is Tonearm's own, not a YouTube Music
            // playlist: its songs, in the order they mix.
            header.mixLocked && songs.isNotEmpty() -> { { actions.playListFromPlaylist(songs, 0, header.playlistId!!) } }
            header.playlistId != null -> { { actions.playItem(playlistItem(header.playlistId!!, header.title)) } }
            songs.isNotEmpty() -> { { actions.playList(songs, 0) } }
            else -> null
        }
        val shuffle: (() -> Unit)? = when {
            spotify != null -> { { actions.spotifyPlay(spotify, null, true) } }
            header.banner -> null
            header.shuffle != null -> { { actions.playWatch(header.shuffle!!) } }
            header.playlistId != null && songs.size > 1 -> {
                { actions.playListFromPlaylist(songs.shuffled(), 0, header.playlistId!!) }
            }
            songs.size > 1 -> { { actions.playList(songs.shuffled(), 0) } }
            else -> null
        }
        // Spotify's arrangement with our own buttons: the page's small
        // actions on the left (save or follow, then its menu, which also
        // has an artist's radio), shuffle and the big round play button at
        // the right end, under the thumb. Save and follow flip at once.
        var saved by remember(header) { mutableStateOf(header.saved) }
        var followed by remember(header) { mutableStateOf(header.followed) }
        Row(
            Modifier.fillMaxWidth().padding(start = 4.dp, end = 16.dp, top = 8.dp, bottom = 6.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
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
                HeroIcon(Icons.heart, filled = isSaved, color = if (isSaved) Tonearm.accent else null) {
                    saved = !isSaved
                    actions.setSaved(playlist, !isSaved, header.title)
                }
            }
            // Download, after save, as Spotify has it: an album's or
            // playlist's songs. A playlist still loading its rest is
            // fetched whole first.
            // Once every song is saved, a tap offers to delete them again.
            if (!header.banner && spotify == null) {
                val downloads = LocalDownloads.current
                var removing by remember { mutableStateOf(false) }
                HeaderDownload(songs) {
                    val ids = songs.mapNotNull { it.videoId }
                    when {
                        ids.all { it in downloads.saved } -> removing = true
                        !complete && header.playlistId != null -> actions.downloadCollection(header.asItem(saved))
                        else -> actions.download(songs)
                    }
                }
                if (removing) {
                    val count = songs.count { downloads.isSaved(it.videoId) }
                    ConfirmDialog(
                        title = "Remove downloads?",
                        text = "${if (count == 1) "1 song" else "$count songs"} from ${header.title} will be deleted from this phone.",
                        confirm = "Remove",
                        onDismiss = { removing = false },
                    ) {
                        removing = false
                        actions.removeDownloads(songs.mapNotNull { it.videoId })
                    }
                }
            }
            // A Spotify playlist has only play and shuffle: its menu is
            // for YouTube Music's.
            if (spotify == null) HeroIcon(Icons.dots, filled = true) {
                val item = header.asItem(saved, pageId, pageParams)
                when {
                    header.banner -> actions.pageMenu(item, followed == true)
                    header.editable && header.playlistId != null -> actions.ownMenu(item, header)
                    else -> actions.menu(item)
                }
            }
            Spacer(Modifier.weight(1f))
            shuffle?.let { HeroIcon(Icons.shuffle, onClick = it) }
            if (canMix) {
                if (mixing == null) {
                    Bone(Modifier.padding(end = 4.dp).size(48.dp), CircleShape)
                } else {
                    // A Tonearm DJ mix always mixes: the button stays on.
                    MixButton(mixing || header.mixLocked) { if (!header.mixLocked) onMixToggle(!mixing) }
                }
            }
            play?.let {
                Spacer(Modifier.width(8.dp))
                PlayDisc(mixed = mixing == true, size = 56.dp, onClick = it)
            }
        }
        if (header.about.isNotEmpty() && header.banner) {
            Dim(header.about, 13.sp, lines = 3, modifier = Modifier.padding(horizontal = 16.dp, vertical = 4.dp))
        }
    }
}

/** A collaborative playlist's members under its title: their avatars,
 *  overlapping, then a "•••" bubble, as YouTube Music has them. */
@Composable
fun MemberStack(avatars: List<String>, onClick: () -> Unit) {
    Row(
        Modifier.clip(RoundedCornerShape(16.dp)).clickable(onClick = onClick).padding(vertical = 2.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        avatars.take(5).forEachIndexed { index, url ->
            Box(
                Modifier.offset(x = (-8 * index).dp).size(28.dp).clip(CircleShape).background(Tonearm.bg).padding(1.5.dp),
            ) {
                Art(url, 25.dp, CircleShape)
            }
        }
        val shift = (-8 * avatars.take(5).size).dp
        Box(
            Modifier.offset(x = shift).size(28.dp).clip(CircleShape).background(Tonearm.bg).padding(1.5.dp)
                .clip(CircleShape).background(Tonearm.raised),
            contentAlignment = Alignment.Center,
        ) {
            Text("•••", color = Tonearm.text, fontFamily = Tonearm.font, fontSize = 9.sp, maxLines = 1)
        }
    }
}

/** An icon on its own in the row under a page's title, as the desktop's
 *  `HeroIcon`: soft white, 28 tall, in a 48dp touch target. */
@Composable
fun HeroIcon(glyph: String, filled: Boolean = false, color: Color? = null, onClick: () -> Unit) {
    Box(
        Modifier.size(48.dp).clip(CircleShape).clickable(onClick = onClick),
        contentAlignment = Alignment.Center,
    ) {
        Icon(glyph, size = 26.sp, filled = filled, color = color ?: Color(0xB3FFFFFF))
    }
}

@Composable
private fun MixButton(mixing: Boolean, onClick: () -> Unit) {
    Box(
        Modifier.size(48.dp).clip(CircleShape).clickable(
            interactionSource = remember { androidx.compose.foundation.interaction.MutableInteractionSource() },
            indication = null,
            onClick = onClick,
        ),
        contentAlignment = Alignment.Center,
    ) {
        SlidersMark(if (mixing) Tonearm.accent else Color(0xB3FFFFFF))
    }
}

@Composable
private fun SlidersMark(color: Color) {
    Canvas(Modifier.size(18.dp)) {
        val stroke = 1.5.dp.toPx()
        val centers = listOf(size.width * 0.18f, size.width * 0.5f, size.width * 0.82f)
        val knobs = listOf(size.height * 0.35f, size.height * 0.68f, size.height * 0.46f)
        centers.forEachIndexed { index, x ->
            drawLine(color, Offset(x, size.height * 0.08f), Offset(x, size.height * 0.92f), stroke, cap = androidx.compose.ui.graphics.StrokeCap.Round)
            drawLine(color, Offset(x - stroke * 1.5f, knobs[index]), Offset(x + stroke * 1.5f, knobs[index]), stroke * 1.4f, cap = androidx.compose.ui.graphics.StrokeCap.Round)
        }
    }
}

@Composable
private fun MixRowLine(row: MixRow?, onEdit: (MixRow) -> Unit) {
    Row(
        Modifier.fillMaxWidth().height(32.dp).padding(start = 80.dp, end = 16.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        if (row == null) {
            Bone(Modifier.width(28.dp).height(12.dp))
            Spacer(Modifier.width(10.dp))
            Bone(Modifier.width(26.dp).height(12.dp))
        } else if (row.analysisState.toInt() != 0) {
            // No tempo or key yet: say why, as the desktop's playlist does.
            // The words and the bar take the same room whichever shows, so
            // the row doesn't move as the analysis goes on.
            val state = row.analysisState.toInt()
            Column(Modifier.width(100.dp), verticalArrangement = Arrangement.spacedBy(3.dp)) {
                if (state == 1) {
                    Title("Analysing ${(row.analysisFraction.coerceIn(0f, 1f) * 100).toInt()}%", size = 12.sp, weight = FontWeight.Medium)
                } else {
                    Dim(if (state == 2) "Queued" else "After a play", 12.sp, lines = 1)
                }
                Box(
                    Modifier.fillMaxWidth().height(3.dp).clip(RoundedCornerShape(2.dp))
                        .background(if (state == 1) Color(0x40FFFFFF) else Color.Transparent),
                ) {
                    if (state == 1) {
                        Box(
                            Modifier.fillMaxWidth(row.analysisFraction.coerceIn(0f, 1f)).fillMaxHeight()
                                .background(Tonearm.accent),
                        )
                    }
                }
            }
        } else {
            Dim(row.bpm, 12.sp, modifier = Modifier.widthIn(min = 28.dp))
            Spacer(Modifier.width(10.dp))
            if (row.key.isNotEmpty()) {
                Box(
                    Modifier.clip(RoundedCornerShape(5.dp))
                        .background(Color(row.keyColor.toInt()))
                        .padding(horizontal = 5.dp, vertical = 1.dp),
                ) {
                    Title(row.key, size = 11.sp, color = Color(0xFF101014), weight = FontWeight.Bold)
                }
            } else Spacer(Modifier.width(26.dp))
        }
        Spacer(Modifier.weight(1f))
        if (row == null) {
            Bone(Modifier.width(58.dp).height(22.dp), RoundedCornerShape(11.dp))
        } else if (row.toVideoId != null) {
            Box(
                Modifier.height(22.dp).clip(RoundedCornerShape(11.dp))
                    .background(Color(0x14FFFFFF))
                    .clickable(
                        interactionSource = remember { androidx.compose.foundation.interaction.MutableInteractionSource() },
                        indication = null,
                    ) { onEdit(row) }
                    .padding(horizontal = 10.dp),
                contentAlignment = Alignment.Center,
            ) {
                Title(row.transition, size = 11.sp, weight = FontWeight.Medium, color = Tonearm.dim)
            }
        } else {
            Spacer(Modifier.width(58.dp))
        }
    }
}

private val albumLabels = setOf("Album", "EP", "Single")

/** The page itself as an item, for its menu: the same lines a long press
 *  on its card gives. `saved` is the page's save state as it is now. */
fun Header.asItem(saved: Boolean?, pageId: String? = null, pageParams: String? = null): Item = Item(
    kind = when {
        banner -> ItemKind.ARTIST
        label in albumLabels -> ItemKind.ALBUM
        else -> ItemKind.PLAYLIST
    },
    title = title, subtitle = listOf(label, byline).filter { it.isNotEmpty() }.joinToString(" • "),
    thumb = thumb, duration = "", videoId = null,
    // The page's own id, so the menu can pin it to Quick access.
    browseId = if (banner) channelId else pageId, playlistId = playlistId, params = if (banner) null else pageParams,
    artist = byline, album = "", explicit = false,
    artists = if (!banner && byline.isNotEmpty()) listOf(Link(byline, bylineId)) else emptyList(),
    albumId = null, libraryPlaylist = if (saved != null) playlistId else null, saved = saved == true,
    color = null, trend = Trend.NONE,
)

/** How a page header's art is shaped: an artist's banner is wider than tall. */
fun headerRatio(banner: Boolean) = if (banner) 1.25f else 1f

/**
 * A page's art across the full width, from the top edge, fading into the
 * page from part way down; a bone sweeps there until it arrives. `over` is
 * drawn on top (the title, at the bottom).
 */
@Composable
fun HeaderArt(url: String, banner: Boolean, motion: String? = null, over: @Composable BoxScope.() -> Unit = {}) {
    Box(Modifier.fillMaxWidth().aspectRatio(headerRatio(banner))) {
        var loaded by remember(url) { mutableStateOf(false) }
        if (!loaded) Bone(Modifier.fillMaxSize(), RectangleShape)
        AsyncImage(
            model = url.ifEmpty { null },
            contentDescription = null,
            contentScale = ContentScale.Crop,
            onSuccess = { loaded = true },
            modifier = Modifier.fillMaxSize(),
        )
        // The moving cover, faded in over the still once it draws.
        motion?.let { MotionCover(it, Modifier.fillMaxSize()) }
        // A square cover keeps more of itself clear before the fade.
        Box(
            Modifier.fillMaxSize().background(
                Brush.verticalGradient(
                    (if (banner) 0.45f else 0.6f) to Color.Transparent,
                    1f to Tonearm.bg,
                ),
            ),
        )
        over()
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
/**
 * Three bars, as the desktop's `Bars`: moving while the song plays, still
 * at their resting heights while it is paused.
 */
@Composable
fun PlayingBars(running: Boolean, color: Color = Color.White, height: Dp = 16.dp) {
    val time = if (running) {
        rememberInfiniteTransition(label = "bars")
            .animateFloat(0f, 3600f, infiniteRepeatable(tween(6_000, easing = LinearEasing)), label = "t").value
    } else 0f
    Row(Modifier.height(height), horizontalArrangement = Arrangement.spacedBy(2.dp), verticalAlignment = Alignment.Bottom) {
        repeat(3) { i ->
            val share = if (running) {
                0.25f + 0.75f * kotlin.math.abs(kotlin.math.sin(Math.toRadians((time * (0.33f + i * 0.07f) + i * 70f).toDouble())).toFloat())
            } else listOf(0.5f, 0.8f, 0.35f)[i]
            Box(Modifier.width(3.5.dp).fillMaxHeight(share).clip(RoundedCornerShape(2.dp)).background(color))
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
    val shape = RoundedCornerShape(16.dp)
    Box(
        Modifier.padding(horizontal = 16.dp, vertical = 4.dp).fillMaxWidth()
            .clip(shape).background(Tonearm.raised)
            .combinedClickable(onClick = onClick, onLongClick = onMenu),
    ) {
        // The cover, blurred and dimmed, as a wash behind the card.
        if (item.thumb.isNotEmpty()) {
            AsyncImage(
                model = item.thumb,
                contentDescription = null,
                contentScale = ContentScale.Crop,
                modifier = Modifier.matchParentSize().blur(40.dp).graphicsLayer { alpha = 0.55f },
            )
            Box(
                Modifier.matchParentSize().background(
                    Brush.horizontalGradient(0f to Color(0x66000000), 1f to Color(0xB3000000)),
                ),
            )
        }
        Row(Modifier.padding(14.dp), verticalAlignment = Alignment.CenterVertically) {
            Art(
                item.thumb, 88.dp,
                if (item.round()) CircleShape else RoundedCornerShape(10.dp),
                width = if (item.wide) 156.dp else 88.dp,
            )
            Column(Modifier.weight(1f).padding(start = 14.dp)) {
                Title(item.title, size = 22.sp, weight = FontWeight.Bold, color = if (playing) Tonearm.accent else Tonearm.text)
                Row(Modifier.padding(top = 4.dp), verticalAlignment = Alignment.CenterVertically) {
                    if (item.explicit) Explicit()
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
            } else if (item.videoId != null || item.playlistId != null || item.browseId != null) {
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
        Modifier.size(size).clip(CircleShape)
            .background(if (accent) Tonearm.accent else Tonearm.text)
            .clickable(onClick = onClick),
        contentAlignment = Alignment.Center,
    ) {
        Icon(glyph, size = (size.value * 0.42f).sp, filled = true, color = if (accent) Tonearm.text else Tonearm.bg)
    }
}

/**
 * The round play button at the top of a page, as the desktop's `PlayDisc`:
 * usually a solid disc in the accent colour; in mix mode a brushed metal
 * disc in a glowing accent ring, parted from it by a thin dark line and a
 * silver rim. The two fade into each other as mix mode turns on or off.
 */
@Composable
fun PlayDisc(mixed: Boolean, size: Dp = 56.dp, onClick: () -> Unit) {
    val level by animateFloatAsState(if (mixed) 1f else 0f, tween(300, easing = FastOutSlowInEasing), label = "mix")
    Box(Modifier.size(size), contentAlignment = Alignment.Center) {
        if (level < 0.99f) {
            Box(Modifier.graphicsLayer { alpha = 1f - level }) {
                RoundButton(Icons.play, accent = true, size = size, onClick = onClick)
            }
        }
        if (level > 0.01f) {
            Box(
                Modifier.size(size).graphicsLayer { alpha = level }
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
                Icon(Icons.play, size = (size.value * 0.46f).sp, filled = true, color = Color.White)
            }
        }
    }
}

/** Whether a list has been scrolled down from its top, for `StatusBar`.
 *  Read from the first item and its offset, which are state, so what
 *  reads it follows the scroll. */
fun androidx.compose.foundation.lazy.LazyListState.scrolledDown(): Boolean =
    firstVisibleItemIndex > 0 || firstVisibleItemScrollOffset > 0

/** A chip, as the desktop's: a rounded rectangle, faintly lit, lit
 *  further while pressed, and white when it is the one picked. Home's
 *  moods, Explore's pages and Search's tabs all use it. */
@Composable
fun Chip(label: String, selected: Boolean = false, onClick: () -> Unit) {
    val press = remember { MutableInteractionSource() }
    val pressed by press.collectIsPressedAsState()
    Box(
        Modifier.height(34.dp).clip(RoundedCornerShape(CHIP_RADIUS))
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
val CHIP_RADIUS = 8.dp

/** The app's one button, as the desktop's `PillButton`: a pill, faintly
 *  lit; white for the main action, red for one that undoes something. */
@Composable
fun PillButton(
    text: String,
    primary: Boolean = false,
    danger: Boolean = false,
    modifier: Modifier = Modifier,
    onClick: () -> Unit,
) {
    val press = remember { MutableInteractionSource() }
    val pressed by press.collectIsPressedAsState()
    val background = when {
        primary -> if (pressed) Color.White else Color(0xFFF0F0F3)
        danger -> if (pressed) Color(0x33FF4F6D) else Color(0x1AFF4F6D)
        else -> if (pressed) Color(0x24FFFFFF) else Color(0x14FFFFFF)
    }
    Box(
        modifier.height(36.dp).clip(RoundedCornerShape(Tonearm.button)).background(background)
            .clickable(interactionSource = press, indication = null, onClick = onClick)
            .padding(horizontal = 18.dp),
        contentAlignment = Alignment.Center,
    ) {
        Text(
            text,
            color = when {
                primary -> Color(0xFF08080A)
                danger -> Color(0xFFFF8095)
                else -> Tonearm.text
            },
            fontFamily = Tonearm.font, fontWeight = FontWeight.SemiBold, fontSize = 14.sp, maxLines = 1,
        )
    }
}

// ------------------------------------------------------------------- pages

/** Pages loaded lately, by `PageView`'s key, with where each was scrolled
 *  to. A page kept for under ten minutes shows as it was; an older one
 *  shows at once too while a newer one loads over it. Read and written on
 *  the main thread only. */
object PageCache {
    private const val FRESH_MS = 10 * 60_000L
    private const val MOST = 30

    class Entry(val page: Page, val at: Long, val index: Int = 0, val offset: Int = 0) {
        fun fresh() = System.currentTimeMillis() - at < FRESH_MS
    }

    private val entries = object : LinkedHashMap<Any, Entry>(16, 0.75f, true) {
        override fun removeEldestEntry(eldest: MutableMap.MutableEntry<Any, Entry>?) = size > MOST
    }

    fun get(key: Any): Entry? = entries[key]

    /** Just loaded: kept as new, at the top. */
    fun loaded(key: Any, page: Page) {
        entries[key] = Entry(page, System.currentTimeMillis())
    }

    /** The same page grown by more shelves: as old as it was. */
    fun update(key: Any, page: Page) {
        val old = entries[key] ?: return
        if (old.page !== page) entries[key] = Entry(page, old.at, old.index, old.offset)
    }

    fun scrolled(key: Any, index: Int, offset: Int) {
        val old = entries[key] ?: return
        entries[key] = Entry(old.page, old.at, index, offset)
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
fun Page.songs(): List<Item> =
    shelves.filter { it.layout == ShelfLayout.LIST }.flatMap { it.items }.filter { it.videoId != null }

/**
 * A page of shelves, loaded with `load`, with more shelves loaded as it is
 * scrolled to the end. `top` goes above the shelves.
 */
@Composable
fun PageView(
    key: Any,
    load: suspend () -> Page,
    more: suspend (String) -> Page,
    actions: Actions,
    /** Above the shelves. Given null while the page loads, when
     *  `topWhileLoading`: Home and Library keep their heading (and Home its
     *  chips) up then, with only what is under them loading. */
    top: (@Composable (Page?) -> Unit)? = null,
    topWhileLoading: Boolean = false,
    /** What stands in for the page while it loads, as on the desktop. */
    skeleton: PageSkeleton = PageSkeleton.Shelves,
    /** The id and params the page was opened with, for its own menu. */
    pageId: String? = null,
    pageParams: String? = null,
    /** The page runs up under the status bar, and `StatusBar` goes over
     *  it: Home, Explore and the pages opened from them. */
    underStatusBar: Boolean = false,
) {
    Box(Modifier.fillMaxSize()) {
        var scrolled by remember(key) { mutableStateOf(false) }
        PageViewBody(key, load, more, actions, top, topWhileLoading, skeleton, pageId, pageParams) { scrolled = it }
        if (underStatusBar) StatusBar(scrolled)
    }
}

@Composable
private fun PageViewBody(
    key: Any,
    load: suspend () -> Page,
    more: suspend (String) -> Page,
    actions: Actions,
    top: (@Composable (Page?) -> Unit)?,
    topWhileLoading: Boolean,
    skeleton: PageSkeleton,
    pageId: String?,
    pageParams: String?,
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
    // Each try to load: Try again, or the phone coming back online, makes
    // another.
    var attempt by remember(key) { mutableIntStateOf(0) }
    LaunchedEffect(key, attempt) {
        if (attempt == 0 && kept != null && kept.fresh()) return@LaunchedEffect
        try {
            page = load().also { PageCache.loaded(key, it) }
            error = null
        } catch (e: Exception) {
            // A kept page stays up when the newer one will not load.
            if (page == null) error = e.message ?: "Couldn't load this page"
        }
    }
    // Failed offline: loads by itself once there is a connection again.
    val online = Connection.online
    LaunchedEffect(online) {
        if (online && error != null && page == null) {
            error = null
            attempt++
        }
    }
    // More shelves scrolled into: kept with the page.
    LaunchedEffect(key, page) { page?.let { PageCache.update(key, it) } }
    val shown = page
    when {
        // A page that keeps its top while loading keeps it on failing too:
        // Library's way to Downloads stays there offline.
        error != null && shown == null -> Column(Modifier.fillMaxSize()) {
            if (topWhileLoading) top?.invoke(null)
            LoadFailed(
                error!!,
                offline = !online || isNetworkFailure(error!!),
                onDownloads = { actions.open(DOWNLOADS_ROUTE, null, "Downloads") },
            ) {
                error = null
                attempt++
            }
        }
        shown == null -> Column(Modifier.fillMaxSize()) {
            if (topWhileLoading) top?.invoke(null)
            PageSkeletonView(skeleton)
        }
        else -> {
            val state = rememberLazyListState(kept?.index ?: 0, kept?.offset ?: 0)
            // Where it was scrolled to, for coming back to it.
            DisposableEffect(key) {
                onDispose { PageCache.scrolled(key, state.firstVisibleItemIndex, state.firstVisibleItemScrollOffset) }
            }
            val header = shown.header
            val playlistId = header?.playlistId
            // Any playlist can mix, as on the desktop: Replay Mix too, not
            // only the user's own.
            val canMix = header?.canMix == true && playlistId != null
            // Tonearm DJ's mixes always mix.
            val mixLocked = header?.mixLocked == true
            // The user's own YouTube Music playlist: songs can come out.
            val canRemove = header?.editable == true && playlistId != null && !(pageId?.startsWith("spotify:") ?: false)
            var removing by remember(key) { mutableStateOf<Item?>(null) }
            val scope = rememberCoroutineScope()
            var mixing by remember(key, playlistId) { mutableStateOf<Boolean?>(if (canMix) null else false) }
            var mixRefresh by remember(key) { mutableIntStateOf(0) }
            var mixRows by remember(key) { mutableStateOf<Map<String, MixRow>>(emptyMap()) }
            val songs = remember(shown) { shown.songs() }
            val songIds = remember(songs) { songs.mapNotNull { it.videoId } }
            val mixItems = remember(songs) { songs.mapNotNull { item -> item.videoId?.let { it to item } }.toMap() }
            // Again after a sync, which can bring mix mode from another device.
            LaunchedEffect(canMix, playlistId, MixSaves.synced) {
                mixing = if (canMix) {
                    mixLocked || withContext(Dispatchers.IO) { actions.playlistMixEnabled(playlistId) }
                } else {
                    false
                }
            }
            LaunchedEffect(canMix, playlistId, mixing, songIds, mixRefresh, MixSaves.count) {
                if (!canMix || mixing != true) {
                    mixRows = emptyMap()
                    return@LaunchedEffect
                }
                while (true) {
                    val rows = withContext(Dispatchers.IO) { actions.mixRows(playlistId, songs.filter { it.videoId != null }) }
                    mixRows = rows.associateBy { it.fromVideoId }
                    if (rows.none { it.analyzing }) break
                    delay(750)
                }
            }
            // "Recommended" under a playlist of the user's own, as on the
            // desktop: once the whole playlist is in, songs like it, each
            // with Add, and Refresh for others. Null while they load.
            val canRecommend = canRemove && shown.continuation == null && songIds.isNotEmpty()
            var recommended by remember(key) { mutableStateOf<List<Item>?>(null) }
            var recommendedBefore by remember(key) { mutableStateOf(emptySet<String>()) }
            var recommendRefresh by remember(key) { mutableIntStateOf(0) }
            LaunchedEffect(canRecommend, recommendRefresh) {
                if (!canRecommend) return@LaunchedEffect
                recommended = null
                val found = try {
                    withContext(Dispatchers.IO) { actions.recommended(songIds, recommendedBefore.toList()) }
                } catch (e: kotlinx.coroutines.CancellationException) {
                    throw e
                } catch (e: Exception) {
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
                            p.copy(shelves = p.shelves.take(1).map { it.copy(items = matches.items) })
                        }
                        if (matches.left > 0u) searched = true
                        else {
                            val missing = matches.missing.toInt()
                            if (searched && missing > 0) {
                                actions.notify(
                                    if (missing == 1) "1 song from this playlist isn't on YouTube Music"
                                    else "$missing songs from this playlist aren't on YouTube Music"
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
            // Each try at the next shelves; a failed one is tried again a
            // few times, then left to Try again at the end of the list.
            var moreAttempt by remember(key) { mutableIntStateOf(0) }
            var moreFailures by remember(key) { mutableIntStateOf(0) }
            val moreStuck = moreFailures >= MORE_RETRIES
            // One loader for the page's life, watching for the end. It sees a
            // load through even while the list scrolls on, then looks again,
            // so a long playlist loads page after page to its last song.
            // (Started afresh on every change, a scroll cancelled the load
            // under way, and the list could stop partway down for good.)
            LaunchedEffect(key) {
                snapshotFlow { Triple(nearEnd, page?.continuation, moreAttempt) }.collect { (near, token, _) ->
                    val current = page
                    if (!near || token == null || current == null || moreFailures >= MORE_RETRIES) return@collect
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
            LaunchedEffect(state) {
                snapshotFlow { state.scrolledDown() }
                    .collect { onScrolled(it) }
            }
            LazyColumn(state = state, contentPadding = PaddingValues(bottom = 24.dp)) {
                // Only on a page without a header: every page with one draws
                // nothing there, and an empty first item made the list
                // count its top as scrolled past, so the status bar went
                // solid over the banner.
                if (shown.header == null) top?.let { t -> item(contentType = "top") { t(shown) } }
                shown.header?.let { h ->
                    item(contentType = "header") {
                        PageHeader(
                            h,
                            shown.songs(),
                            actions,
                            complete = shown.continuation == null,
                            canMix = canMix,
                            mixing = mixing,
                            onMixToggle = { on ->
                                val id = playlistId ?: return@PageHeader
                                mixing = on
                                actions.setPlaylistMix(id, on) { mixRefresh++ }
                            },
                            pageId = pageId,
                            pageParams = pageParams,
                        )
                    }
                }
                val onAlbum = shown.header?.label in setOf("Album", "EP", "Single")
                // A Tonearm DJ mix's songs play from it, so they mix.
                val sourcePlaylist = playlistId?.takeIf { shown.header?.label == "Playlist" || mixLocked }
                shown.shelves.forEach {
                    shelf(it, actions, onAlbum, mixing == true, mixRows, sourcePlaylist, mixItems, spotifyId,
                        onRemove = if (canRemove) ({ removing = it }) else null)
                }
                // The next shelves on their way: rows of bones, as the
                // desktop shows under a list still loading.
                if (loadingMore) items(3) { RowSkeleton(it + 5) }
                if (canRecommend) {
                    item(contentType = "title") {
                        Column(Modifier.fillMaxWidth().padding(start = 16.dp, end = 16.dp, top = 28.dp, bottom = 10.dp)) {
                            Title("Recommended", size = 20.sp, weight = FontWeight.Bold)
                            Dim("Based on what’s in this playlist")
                        }
                    }
                    val picks = recommended
                    when {
                        picks == null -> items(3) { RowSkeleton(it + 2) }
                        picks.isEmpty() -> item(contentType = "note") {
                            Dim("No suggestions right now. Try Refresh.", modifier = Modifier.padding(horizontal = 16.dp, vertical = 12.dp))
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
                                    val id = item.videoId ?: return@PillButton
                                    recommended = recommended?.filter { it !== item }
                                    scope.launch {
                                        try {
                                            withContext(Dispatchers.IO) { actions.addToPlaylistNow(playlistId, id) }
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
        }
    }
}

@Composable
fun Loading(modifier: Modifier = Modifier.fillMaxSize()) {
    Box(modifier.fillMaxWidth(), contentAlignment = Alignment.Center) {
        CircularProgressIndicator(color = Tonearm.accent, strokeWidth = 2.dp, modifier = Modifier.size(28.dp))
    }
}

@Composable
fun LoadFailed(message: String, offline: Boolean, onDownloads: () -> Unit, onRetry: () -> Unit) {
    LoadFailedView(message, offline, onDownloads, onRetry)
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
private fun LoadFailedView(message: String, offline: Boolean, onDownloads: () -> Unit, onRetry: () -> Unit) {
    Column(
        Modifier.fillMaxSize().padding(32.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.Center,
    ) {
        Title(if (offline) "You're offline" else "Couldn't load this page", size = 20.sp, weight = FontWeight.Bold)
        Spacer(Modifier.height(8.dp))
        Text(
            if (offline) {
                "Check your connection. This page loads by itself once you're back online, and songs you've downloaded still play."
            } else {
                message
            },
            color = Tonearm.dim, fontFamily = Tonearm.font, fontSize = 15.sp, lineHeight = 21.sp,
            textAlign = TextAlign.Center, maxLines = 5, overflow = TextOverflow.Ellipsis,
        )
        Spacer(Modifier.height(20.dp))
        Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
            if (offline) PillButton("Downloads", primary = true, onClick = onDownloads)
            PillButton("Try again", onClick = onRetry)
        }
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
        modifier.height(48.dp).clip(RoundedCornerShape(Tonearm.button)).background(Tonearm.text)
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
