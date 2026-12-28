package app.tonearm

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.foundation.lazy.items
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.withContext
import uniffi.tonearm_android.Item
import uniffi.tonearm_android.PartySwapOffer
import uniffi.tonearm_android.Tonearm as Core

/** The song of yours in a Party's queue that Swap song is open for, from its
 *  row or its menu; App shows the sheet while it is set. */
object SwapSong {
    var open by mutableStateOf<PartySwapOffer?>(null)

    suspend fun offer(core: Core, videoId: String) {
        open = withContext(Dispatchers.IO) { core.partySwapOffer(videoId) }
    }
}

/**
 * Another song for the exact place of one of yours in the Party: your others
 * waiting and the ones played lately, or what a search finds. A tap swaps.
 */
@Composable
fun SwapSongSheet(offer: PartySwapOffer, core: Core, onToast: (String) -> Unit, onPick: (Item) -> Unit, onClose: () -> Unit) {
    var query by remember(offer) { mutableStateOf("") }
    // The songs found for `query`; null while they are looked for.
    var found by remember(offer) { mutableStateOf<List<Item>?>(null) }
    var failure by remember(offer) { mutableStateOf<String?>(null) }
    LaunchedEffect(offer, query, Connection.online) {
        found = null
        failure = null
        val words = query.trim()
        if (words.isEmpty()) return@LaunchedEffect
        // Once the typing stops.
        delay(300)
        val answer = withContext(Dispatchers.IO) { runCatching { core.partySwapSearch(words) } }
        failure = answer.exceptionOrNull()?.let { failureText(it.message, "Couldn't search") }
        found = answer.getOrDefault(emptyList()).filter { it.videoId != offer.old.videoId }
    }
    // Its turn came, or it was taken out. Not once a pick closed the sheet,
    // which is still here while it slides away.
    LaunchedEffect(offer) {
        while (SwapSong.open != null) {
            val over = withContext(Dispatchers.IO) { core.partySwapOver(offer.old) }
            if (over != null && SwapSong.open != null) {
                onClose()
                over.told?.let(onToast)
            }
            delay(400)
        }
    }
    SheetFrame {
        Column(Modifier.padding(horizontal = 20.dp, vertical = 14.dp)) {
            Title("Swap song", size = 20.sp, weight = FontWeight.Bold)
            Dim("Instead of ${offer.old.title}", 13.sp, modifier = Modifier.padding(top = 2.dp, bottom = 12.dp))
            Field(query, { query = it }, "Find a song")
        }
        SheetLine()
        ArrivesAfter(query.isNotBlank() && found == null)
        LazyColumn(Modifier.fillMaxWidth().height(pickHeight()), contentPadding = PaddingValues(vertical = 6.dp)) {
            val songs = found
            when {
                query.isBlank() -> {
                    songs("Your other picks", offer.others, onPick)
                    songs("Played lately", offer.lately, onPick)
                    if (offer.others.isEmpty() && offer.lately.isEmpty()) note("Search for any song on YouTube Music.")
                }
                songs == null -> items(6) { Bones { SongPick(uniffi.tonearm_android.blankItem(it.toUInt())) {} } }
                songs.isEmpty() -> note(failure ?: "No songs found")
                else -> songs("", songs, onPick)
            }
        }
    }
}

private fun LazyListScope.note(text: String) = item { Dim(text, 14.sp, lines = 3, modifier = Modifier.padding(horizontal = 20.dp, vertical = 8.dp)) }

private fun LazyListScope.songs(heading: String, songs: List<Item>, onPick: (Item) -> Unit) {
    if (songs.isEmpty()) return
    if (heading.isNotEmpty()) item { Title(heading, weight = FontWeight.Bold, modifier = Modifier.padding(horizontal = 20.dp, vertical = 6.dp)) }
    items(songs) { song -> SongPick(song) { onPick(song) } }
}

@Composable
private fun SongPick(song: Item, onClick: () -> Unit) = ArtRow(
    song.title,
    song.line(),
    art = { Art(song.thumb, 44.dp) },
    modifier = Modifier.padding(horizontal = 8.dp).clip(Tonearm.rowShape).clickable(onClick = onClick)
        .height(60.dp).padding(horizontal = 12.dp),
)
