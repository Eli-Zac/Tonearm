package app.tonearm

import androidx.compose.animation.core.FastOutSlowInEasing
import androidx.compose.animation.core.RepeatMode
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.infiniteRepeatable
import androidx.compose.animation.core.rememberInfiniteTransition
import androidx.compose.animation.core.tween
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import uniffi.tonearm_android.Item
import uniffi.tonearm_android.Suggestions

/**
 * The list under the search box, as the desktop's: with nothing typed, the
 * recent searches; as you type, up to five suggested searches with the
 * typed part bold, then the first few results of the search itself. Blank
 * rows stand in while the first list for what is typed is fetched.
 */
@Composable
fun SuggestList(
    typed: String,
    recent: List<String>,
    found: Suggestions?,
    loading: Boolean,
    onSearch: (String) -> Unit,
    onItem: (Item) -> Unit,
    onItemMenu: (Item) -> Unit,
    modifier: Modifier = Modifier,
    state: androidx.compose.foundation.lazy.LazyListState = androidx.compose.foundation.lazy.rememberLazyListState(),
) {
    ArrivesAfter(loading && found == null)
    ArrivesAfter(found?.more == true)
    // Under a pinned header (Search's box): starts below it, scrolls up
    // under it.
    LazyColumn(modifier.fillMaxSize(), state = state, contentPadding = PaddingValues(start = 8.dp, end = 8.dp, top = 2.dp + LocalPinnedHeight.current, bottom = 2.dp + LocalUnderPlayer.current)) {
        if (typed.isBlank()) {
            if (recent.isNotEmpty()) {
                item("recent-title") {
                    Text(
                        "Recent searches", color = Tonearm.dim, fontFamily = Tonearm.font,
                        fontWeight = FontWeight.Bold, fontSize = 12.sp,
                        modifier = Modifier.height(28.dp).padding(start = 14.dp).wrapContentHeight(Alignment.CenterVertically),
                    )
                }
            }
            items(recent, key = { "recent:$it" }) { query ->
                SearchRow(Icons.recent, query, "") { onSearch(query) }
            }
            return@LazyColumn
        }
        if (found == null) {
            // As the list nearly always comes: five searches, then four results.
            if (loading) {
                items(5) { Bones { SearchRow(Icons.search, uniffi.tonearm_android.blankItem(it.toUInt()).title, "") {} } }
                items(4) { Bones { SuggestItemRow(uniffi.tonearm_android.blankItem(it.toUInt()), {}, {}) } }
            }
            else if (!Connection.online) item("offline") {
                Dim(OFFLINE, 15.sp, lines = 2, modifier = Modifier.padding(horizontal = 14.dp, vertical = 12.dp))
            }
            return@LazyColumn
        }
        items(found.searches, key = { "search:${it.query}" }) { s ->
            SearchRow(Icons.search, s.head, s.tail) { onSearch(s.query) }
        }
        // As many as there will be results.
        if (found.more) items(4, key = { "blank:$it" }) { Bones { SuggestItemRow(uniffi.tonearm_android.blankItem(it.toUInt()), {}, {}) } }
        items(found.items.size, key = { "item:$it" }) { i ->
            val item = found.items[i]
            SuggestItemRow(item, { onItem(item) }, { onItemMenu(item) })
        }
    }
}

/** A search to run: the icon, then `head` bold and `tail` plain. */
@Composable
private fun SearchRow(glyph: String, head: String, tail: String, onClick: () -> Unit) {
    Row(
        Modifier.fillMaxWidth().height(48.dp).clip(Tonearm.rowShape).clickable(onClick = onClick)
            .padding(start = 8.dp, end = 14.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Box(Modifier.width(44.dp), contentAlignment = Alignment.Center) {
            Icon(glyph, tone = IconTone.Idle, role = IconRole.Control)
        }
        Spacer(Modifier.width(12.dp))
        if (LocalBones.current) Title(head, size = 16.sp) else Text(
            buildAnnotatedString {
                withStyle(SpanStyle(color = Tonearm.text, fontWeight = FontWeight.Bold)) { append(head) }
                withStyle(SpanStyle(color = Color(0xCCFFFFFF))) { append(tail) }
            },
            fontFamily = Tonearm.font, fontSize = 16.sp, maxLines = 1, overflow = TextOverflow.Ellipsis,
        )
    }
}

/** One of the search's first results: its art, name and what it is. */
@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun SuggestItemRow(item: Item, onClick: () -> Unit, onLongClick: () -> Unit) {
    Row(
        Modifier.fillMaxWidth().height(60.dp).clip(Tonearm.rowShape)
            .combinedClickable(onClick = onClick, onLongClick = onLongClick)
            .padding(start = 8.dp, end = 14.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Art(item.thumb, 44.dp, if (item.round()) CircleShape else Tonearm.artShape(44.dp))
        Column(Modifier.weight(1f).padding(start = 12.dp), verticalArrangement = Arrangement.spacedBy(3.dp)) {
            Title(item.title, size = 16.sp)
            Dim(item.cardLine, 13.sp)
        }
    }
}
