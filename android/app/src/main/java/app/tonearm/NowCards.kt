package app.tonearm

import androidx.compose.animation.animateContentSize
import androidx.compose.animation.core.tween
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.RectangleShape
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import uniffi.tonearm_android.ArtistAbout
import uniffi.tonearm_android.CreditLine
import uniffi.tonearm_android.Song
import uniffi.tonearm_android.SongTempo
import uniffi.tonearm_android.Tonearm as Core

/** A card's inside edge: its words, and its rows' art. */
private val INSET = 16.dp

/** People shown before Show more, as the desktop's. */
private const val PEOPLE_SHOWN = 3

/** The cards under the player, as the desktop's Now playing panel: next in
 *  queue, the artist, and who made the song. */
@Composable
fun NowCards(
    core: Core,
    now: NowPlaying,
    song: Song?,
    onQueue: () -> Unit,
    onOpenArtist: (id: String, name: String) -> Unit,
    onFollow: (channelId: String, follow: Boolean, name: String) -> Unit,
    onMenu: (Song) -> Unit,
    modifier: Modifier = Modifier,
    arriving: () -> Boolean = { false },
) {
    // The cards out of sight below wait for the page to finish sliding up.
    val here by remember { derivedStateOf { !arriving() } }
    Column(modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(16.dp)) {
        NextCard(core, now, onQueue, onMenu)
        if (song != null && here) {
            ArtistCard(core, song, onOpenArtist, onFollow)
            CreditsCard(core, song, onOpenArtist)
        }
    }
}

@Composable
private fun NowCard(title: String, button: String = "", onButton: () -> Unit = {}, content: @Composable ColumnScope.() -> Unit) {
    Column(Modifier.fillMaxWidth().clip(Tonearm.panelShape).background(Color(0x0DFFFFFF))) {
        // The whole line presses its button, as a section's heading does.
        val line = if (button.isEmpty()) Modifier else Modifier.clickable(remember { MutableInteractionSource() }, indication = null, onClick = onButton)
        Row(Modifier.fillMaxWidth().then(line).height(lineHeight(48)), verticalAlignment = Alignment.CenterVertically) {
            Title(title, size = 15.sp, weight = FontWeight.Bold, modifier = Modifier.weight(1f).padding(start = INSET))
            if (button.isNotEmpty()) {
                PillButton(button, small = true, modifier = Modifier.padding(end = INSET), onClick = onButton)
            }
        }
        content()
    }
}

@Composable
private fun NextCard(core: Core, now: NowPlaying, onQueue: () -> Unit, onMenu: (Song) -> Unit) {
    val scope = rememberCoroutineScope()
    var looked by remember { mutableStateOf(false) }
    val next by produceState<UpNext?>(null, now.queueVersion, now.id) {
        value = withContext(Dispatchers.IO) {
            upNextRows(core.queue(), core.playback().index.toInt(), core.queueParts()).firstOrNull { it !is UpNext.Heading }
        }
        // Autoplay's songs can be a moment behind the last of the queue's own.
        if (value == null) delay(AUTOPLAY_WAIT_MS)
        looked = true
    }
    val coming = (next as? UpNext.Track)?.song
    ArrivesAfter(next == null)
    NowCard("Next in queue", "Open queue", onQueue) {
        Box(Modifier.fillMaxWidth().height(queueRow + 8.dp).padding(start = INSET - 4.dp, end = INSET - 8.dp), contentAlignment = Alignment.TopStart) {
            when (val row = next) {
                is UpNext.Track -> QueueRow(
                    core, row.song, rememberTempo(core, coming?.videoId), current = false,
                    onClick = { scope.launch(Dispatchers.IO) { runCatching { core.skipTo(row.place.toUInt()) } } },
                    onLongClick = { onMenu(row.song) },
                )
                is UpNext.Dj -> DjQueueRow(core, Modifier.padding(end = 8.dp))
                else ->
                    if (looked) Box(Modifier.height(queueRow).padding(start = 4.dp), contentAlignment = Alignment.CenterStart) { Dim("Nothing after this song") }
                    else ArtRowBones(Modifier.height(queueRow).padding(start = 4.dp))
            }
        }
    }
}

@Composable
private fun ArtistCard(
    core: Core,
    song: Song,
    onOpenArtist: (String, String) -> Unit,
    onFollow: (String, Boolean, String) -> Unit,
) {
    var looked by remember(song.videoId) { mutableStateOf(false) }
    val artist by produceState(remember(song.videoId) { core.artistKnown(song) }, song.videoId, Connection.online) {
        value = core.artistKnown(song) ?: withContext(Dispatchers.IO) { runCatching { core.songArtist(song) }.getOrNull() }
        looked = true
    }
    ArrivesAfter(artist == null)
    if (looked && artist == null) return
    val shown = artist
    BoxWithConstraints(
        Modifier.fillMaxWidth().clip(Tonearm.panelShape).background(Color(0x0DFFFFFF))
            .clickable(enabled = shown != null) { shown?.let { onOpenArtist(it.id, it.name) } }
            .animateContentSize(tween(240, easing = panelEasing)),
    ) {
        val width = maxWidth
        Column {
            val height = width * 0.62f
            if (shown == null) Bone(Modifier.size(width, height), RectangleShape)
            else Art(shown.picture, height, RectangleShape, width = width)
            Column(Modifier.fillMaxWidth().padding(horizontal = INSET, vertical = 12.dp).height(lineHeight(58)), verticalArrangement = Arrangement.Center) {
                if (shown == null) TextBones() else {
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Title(shown.name, size = 17.sp, weight = FontWeight.Bold, modifier = Modifier.weight(1f))
                        FollowButton(shown, onFollow)
                    }
                    if (shown.line.isNotEmpty()) Dim(shown.line, modifier = Modifier.padding(top = 2.dp))
                }
            }
            if (shown != null && shown.about.isNotEmpty()) {
                Dim(shown.about, lines = 3, modifier = Modifier.padding(start = INSET, end = INSET, bottom = INSET))
            }
        }
        // A shade under the title, so it reads on a light picture.
        Box(
            Modifier.fillMaxWidth().height(64.dp)
                .background(androidx.compose.ui.graphics.Brush.verticalGradient(listOf(Color(0x80000000), Color.Transparent))),
        )
        Box(Modifier.height(lineHeight(48)).padding(start = INSET), contentAlignment = Alignment.CenterStart) {
            Title("About the artist", size = 15.sp, weight = FontWeight.Bold)
        }
    }
}

@Composable
private fun FollowButton(artist: ArtistAbout, onFollow: (String, Boolean, String) -> Unit) {
    val channel = artist.channelId ?: return
    var followed by remember(artist, Undone.count) { mutableStateOf(artist.followed) }
    PillButton(if (followed) "Following" else "Follow", modifier = Modifier.padding(start = 12.dp), small = true) {
        followed = !followed
        onFollow(channel, followed, artist.name)
    }
}

/** Who made the song: people with their pictures when Spotify knows it,
 *  else YouTube Music's own credits as text. */
@Composable
private fun CreditsCard(core: Core, song: Song, onOpenArtist: (String, String) -> Unit) {
    val credits by produceState(remember(song.videoId) { core.creditsKnown(song) }, song.videoId, Connection.online) {
        value = core.creditsKnown(song) ?: withContext(Dispatchers.IO) { runCatching { core.songCredits(song) }.getOrDefault(emptyList()) }
    }
    val lines = credits
    ArrivesAfter(lines == null)
    if (lines != null && lines.isEmpty()) return
    var open by remember(song.videoId) { mutableStateOf(false) }
    val people = lines.orEmpty().filter { it.person }
    val shown = if (open) people else people.take(PEOPLE_SHOWN)
    val pictures = remember(song.videoId) { mutableStateMapOf<String, String>() }
    LaunchedEffect(song.videoId, shown.size) {
        for (person in shown.filter { it.link !in pictures }) {
            withContext(Dispatchers.IO) { runCatching { core.creditPicture(person) }.getOrNull() }?.let { pictures[person.link] = it }
        }
    }
    val more = people.size - PEOPLE_SHOWN
    NowCard("Credits", if (more <= 0) "" else if (open) "Show less" else "Show $more more", { open = !open }) {
        Column(Modifier.fillMaxWidth().animateContentSize(tween(240, easing = panelEasing)).padding(bottom = 8.dp)) {
            if (lines == null) repeat(PEOPLE_SHOWN) { ArtRowBones(Modifier.height(queueRow).padding(horizontal = INSET), CircleShape) }
            for (person in shown) {
                ArtRow(
                    person.names, person.role,
                    art = { pictures[person.link]?.let { Art(it, 48.dp, CircleShape) } ?: PartyAvatar(person.names, 48.dp) },
                    modifier = Modifier.clickable { onOpenArtist(person.link, person.names) }.height(queueRow).padding(horizontal = INSET),
                )
            }
            for (line in lines.orEmpty().filter { !it.person }) TextLine(line)
        }
    }
}

@Composable
private fun TextLine(line: CreditLine) {
    if (line.foot) {
        Dim("${line.role} ${line.names}", 12.sp, modifier = Modifier.padding(horizontal = INSET, vertical = 5.dp))
        return
    }
    Row(Modifier.fillMaxWidth().padding(horizontal = INSET, vertical = 3.dp)) {
        Dim(line.role, modifier = Modifier.width(110.dp))
        Title(line.names, size = 14.sp, lines = Int.MAX_VALUE, modifier = Modifier.weight(1f))
    }
}

/** A song's tempo and key once it is analysed. [atOnce]: those known already
 *  are there from the first frame, for one song rather than a list's rows. */
@Composable
internal fun rememberTempo(core: Core, videoId: String?, atOnce: Boolean = false): SongTempo? {
    fun known() = videoId?.takeIf { atOnce }?.let { core.songTempos(listOf(it))[it] }
    val tempo by produceState(remember { known() }, videoId) {
        value = known()
        val id = videoId ?: return@produceState
        var seen: ULong? = null
        while (value == null) {
            val version = core.analysisVersion()
            if (version != seen) {
                seen = version
                value = withContext(Dispatchers.IO) { core.songTempos(listOf(id))[id] }
            }
            delay(1000)
        }
    }
    return tempo
}

private const val AUTOPLAY_WAIT_MS = 6000L
