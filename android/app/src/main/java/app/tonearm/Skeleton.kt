package app.tonearm

import android.os.SystemClock
import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.LinearEasing
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.ui.graphics.graphicsLayer
import kotlinx.coroutines.delay
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.infiniteRepeatable
import androidx.compose.animation.core.rememberInfiniteTransition
import androidx.compose.animation.core.tween
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.ui.Alignment
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.RectangleShape
import androidx.compose.ui.graphics.Shape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.layout.positionInWindow
import androidx.compose.ui.platform.LocalWindowInfo
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.foundation.background

/** How long the bands take to move up one gap, as the desktop's. */
private const val SWEEP_MS = 2000L

/**
 * The desktop's `Bone`, which every skeleton is built from: a faint block
 * with a band of light sweeping left to right across it. The band's place
 * is worked out across the whole window from one shared clock, so a single
 * wave passes over every bone on the screen together, as on the desktop.
 *
 * The desktop's bands are 800px wide, 1100px apart, moving 550px a second over a
 * window about 1400px across; here the same proportions of the phone's
 * width. It moves in the draw phase only, so it costs no recomposition.
 *
 * With `appearAfterMs`, it shows only once that long has gone by, fading in:
 * for what is often found at once, as a song's details and lyrics from the
 * cache, so a skeleton never flashes up for a frame or two before them.
 */
/** A song's analysis state, as the core gives it in a playlist row
 *  (`analysis_state`): done, worked out here, waiting its turn, left for
 *  after a play, or being fetched from the community's analyses. */
object Analysis {
    const val DONE = 0
    const val WORKING = 1
    const val QUEUED = 2
    const val AFTER_A_PLAY = 3
    const val FETCHING = 4
}

/**
 * A song's analysis under way, in a playlist row: a bar with "Analysing" in
 * it, the shape of every chip. Worked out here, it fills as it goes; while
 * it's [fetching] from the community's analyses it shimmers as a [Bone], as
 * the mix editor's tempo and key do while they load.
 */
@Composable
fun AnalysisPill(fetching: Boolean, fraction: Float, modifier: Modifier = Modifier) {
    val done = fraction.coerceIn(0f, 1f)
    Box(modifier.width(100.dp).height(22.dp), contentAlignment = Alignment.Center) {
        if (fetching) {
            Bone(Modifier.matchParentSize(), Tonearm.iconShape)
        } else {
            Box(Modifier.matchParentSize().clip(Tonearm.iconShape).background(Tonearm.faint.copy(alpha = 0.18f))) {
                Box(Modifier.fillMaxHeight().fillMaxWidth(done).background(Tonearm.accent))
            }
        }
        Title(if (fetching) "Analysing" else "Analysing ${(done * 100).toInt()}%", size = 12.sp, weight = FontWeight.SemiBold)
    }
}

@Composable
fun Bone(modifier: Modifier, shape: Shape = Tonearm.textBone, appearAfterMs: Int = 0) {
    val shown = remember { Animatable(if (appearAfterMs > 0) 0f else 1f) }
    if (appearAfterMs > 0) {
        LaunchedEffect(Unit) {
            delay(appearAfterMs.toLong())
            shown.animateTo(1f, tween(200))
        }
    }
    // Only to redraw every frame; the place comes from the clock, so bones
    // that appeared at different times still share one wave.
    val tick by rememberInfiniteTransition(label = "bone").animateFloat(
        0f, 1f, infiniteRepeatable(tween(SWEEP_MS.toInt(), easing = LinearEasing)), label = "tick",
    )
    val screen = LocalWindowInfo.current.containerSize.width.toFloat()
    var left by remember { mutableFloatStateOf(0f) }
    Box(
        modifier
            .graphicsLayer { alpha = shown.value }
            .clip(shape)
            .onGloballyPositioned { left = it.positionInWindow().x }
            .drawBehind {
                @Suppress("UNUSED_EXPRESSION") tick
                // Bands one after another, a gap apart, moving one gap
                // every SWEEP_MS: always one in sight, never a wait.
                val phase = (SystemClock.uptimeMillis() % SWEEP_MS) / SWEEP_MS.toFloat()
                val band = screen * 0.57f
                val gap = screen * 0.8f
                var start = ((phase * gap - left) % gap + gap) % gap - gap
                drawRect(BASE)
                while (start < size.width) {
                    drawRect(
                        Brush.horizontalGradient(
                            0f to Color.Transparent, 0.5f to LIGHT, 1f to Color.Transparent,
                            startX = start, endX = start + band,
                        ),
                    )
                    start += gap
                }
            },
    )
}

/** What a page looks like while it loads, as the desktop's `SkeletonPage`
 *  styles and `SkeletonDetail`, at the phone's own sizes. */
enum class PageSkeleton {
    /** Home: a row of chips over shelves of cards. */
    Chips,
    /** Home under its chips and Quick access: Tonearm Mixes' shelf with its
     *  strip, then shelves of cards. */
    Home,
    /** Shelves of cards: Library and the other tabs. */
    Shelves,
    /** Explore: its three pages' chips over shelves of cards. */
    Explore,
    /** A list of rows: search results. */
    Rows,
    /** An album or playlist: its cover, title and buttons over rows. */
    Detail,
    /** An artist: the same with a round picture. */
    Artist,
    /** A Spotify playlist: as `Detail`, with only shuffle and play. */
    Spotify,
}

/** The skeleton for a page, filling the room it is given. It doesn't
 *  scroll: it is gone as soon as the page is there. `long` runs it on
 *  well past the screen, for a page's list to scroll through while it
 *  loads. */
@Composable
fun PageSkeletonView(kind: PageSkeleton, modifier: Modifier = Modifier, long: Boolean = false) {
    val shelves = if (long) 8 else 3
    val rows = if (long) 24 else 10
    Column(if (long) modifier.fillMaxWidth() else modifier.fillMaxSize().clipToBounds()) {
        when (kind) {
            PageSkeleton.Chips -> {
                ChipsSkeleton()
                // Quick access, then Tonearm Mixes' shelf with its strip.
                ShelfSkeleton(0)
                DjShelfSkeleton()
                repeat(shelves - 1) { ShelfSkeleton(it * 3 + 3) }
            }
            PageSkeleton.Shelves -> repeat(shelves) { ShelfSkeleton(it * 3) }
            PageSkeleton.Home -> {
                DjShelfSkeleton()
                repeat(shelves - 1) { ShelfSkeleton(it * 3 + 3) }
            }
            PageSkeleton.Explore -> {
                // New releases, Charts, Moods & genres, where the shelf of
                // buttons puts them (`ShelfView`'s button row).
                ChipsSkeleton(widths = listOf(118, 73, 137), modifier = Modifier.padding(bottom = 4.dp))
                repeat(shelves) { ShelfSkeleton(it * 3) }
            }
            PageSkeleton.Rows -> {
                Bone(
                    Modifier.padding(start = 16.dp, top = 22.dp, bottom = 10.dp).width(130.dp).height(20.dp),
                    Tonearm.textBone,
                )
                repeat(rows) { RowSkeleton(it + 2) }
            }
            PageSkeleton.Detail, PageSkeleton.Artist, PageSkeleton.Spotify -> {
                // Laid out as PageHeader, piece for piece, so nothing moves
                // when the page comes: the art across the top from the edge
                // (the title is drawn over it), the lines under it, then the
                // row of buttons with the play disc at the right end.
                val artist = kind == PageSkeleton.Artist
                Bone(
                    Modifier.fillMaxWidth().aspectRatio(headerRatio(artist)),
                    androidx.compose.ui.graphics.RectangleShape,
                )
                Column(Modifier.padding(horizontal = 16.dp, vertical = 6.dp)) {
                    // An album's artist (15sp), then its label and meta (13sp);
                    // an artist has the label and meta alone.
                    if (!artist) TextBone(width = 120.dp, line = 19.dp)
                    TextBone(width = if (artist) 230.dp else 170.dp, line = 17.dp, modifier = Modifier.padding(top = 2.dp))
                }
                Row(
                    Modifier.fillMaxWidth().padding(start = 4.dp, end = 16.dp, top = 8.dp, bottom = 6.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    if (artist) {
                        // Follow, then the page's menu.
                        Bone(Modifier.padding(start = 12.dp, end = 4.dp).size(width = 96.dp, height = 36.dp), Tonearm.chipShape)
                        IconBone()
                    } else if (kind == PageSkeleton.Detail) {
                        // Save, download, then the page's menu.
                        repeat(3) { IconBone() }
                    }
                    Spacer(Modifier.weight(1f))
                    if (!artist) IconBone()
                    Spacer(Modifier.width(8.dp))
                    Bone(Modifier.size(56.dp), CircleShape)
                }
                if (artist) {
                    // About the artist: three lines.
                    Column(Modifier.padding(horizontal = 16.dp, vertical = 4.dp)) {
                        TextBone(width = 340.dp, line = 17.dp)
                        TextBone(width = 320.dp, line = 17.dp)
                        TextBone(width = 210.dp, line = 17.dp)
                    }
                    // Their "Popular" shelf's title, then its numbered songs.
                    Bone(
                        Modifier.padding(start = 16.dp, top = 22.dp, bottom = 10.dp).width(90.dp).height(20.dp),
                        Tonearm.textBone,
                    )
                }
                repeat(if (long) rows else 8) { RowSkeleton(it + 2) }
            }
        }
    }
}

/** Chips while there are none yet to show: Home's moods, or Explore's
 *  pages at `widths` (in dp). Shaped as `Chip`. */
@Composable
fun ChipsSkeleton(widths: List<Int> = List(6) { i -> 78 + 16 * (i * 2 % 3) }, modifier: Modifier = Modifier) {
    Row(
        modifier.fillMaxWidth().horizontalScroll(rememberScrollState(), enabled = false).padding(horizontal = 16.dp),
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        widths.forEach { w -> Bone(Modifier.width(w.dp).height(34.dp), Tonearm.iconShape) }
    }
}

/** A shelf: its title and a row of cards running off the edge, as the
 *  desktop's `SkeletonShelf`, at the phone's card size. */
@Composable
private fun ShelfSkeleton(seed: Int) {
    Column {
        Bone(
            Modifier.padding(start = 16.dp, top = 24.dp, bottom = 12.dp).width((130 + seed * 37 % 4 * 24).dp).height(20.dp),
            Tonearm.textBone,
        )
        Row(
            Modifier.fillMaxWidth().horizontalScroll(rememberScrollState(), enabled = false).padding(horizontal = 16.dp),
            horizontalArrangement = Arrangement.spacedBy(14.dp),
        ) {
            repeat(4) { i -> CardSkeleton(seed + i) }
        }
    }
}

/** Tonearm Mixes' shelf: its title, the strip counting down to the next
 *  mixes (the card shrunk), then its cards. */
@Composable
private fun DjShelfSkeleton() {
    Column {
        Bone(
            Modifier.padding(start = 16.dp, top = 24.dp, bottom = 12.dp).width(130.dp).height(20.dp),
            Tonearm.textBone,
        )
        Bone(Modifier.padding(horizontal = 16.dp).fillMaxWidth().height(56.dp), Tonearm.tileShape)
        Spacer(Modifier.height(14.dp))
        Row(
            Modifier.fillMaxWidth().horizontalScroll(rememberScrollState(), enabled = false).padding(horizontal = 16.dp),
            horizontalArrangement = Arrangement.spacedBy(14.dp),
        ) {
            repeat(4) { i -> CardSkeleton(7 + i) }
        }
    }
}

/** A card, as ItemCard: the cover, its title and a line under it. */
@Composable
internal fun CardSkeleton(seed: Int) {
    Column(Modifier.width(150.dp)) {
        Bone(Modifier.size(150.dp), Tonearm.artShape(150.dp))
        Bone(Modifier.padding(top = 10.dp).fillMaxWidth(0.8f - (seed * 5 % 4) * 0.08f).height(11.dp))
        Bone(Modifier.padding(top = 8.dp).fillMaxWidth(0.5f - (seed * 3 % 3) * 0.07f).height(9.dp))
    }
}

/** A row, as ItemRow: the cover and two lines, their lengths varied by
 *  `seed` so a stack doesn't look stamped out. */
@Composable
fun RowSkeleton(seed: Int) {
    Row(Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 7.dp), verticalAlignment = Alignment.CenterVertically) {
        Bone(Modifier.size(50.dp), Tonearm.artShape(50.dp))
        TextBones(Modifier.weight(1f).padding(start = 14.dp), seed)
    }
}

/** A row's bones on a card, its art 48 dp and shaped as [shape]. */
@Composable
fun ArtRowBones(modifier: Modifier, shape: Shape = Tonearm.artShape(48.dp)) {
    Row(modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
        Bone(Modifier.size(48.dp), shape)
        TextBones(Modifier.weight(1f).padding(start = 14.dp))
    }
}

/** A title over a line. */
@Composable
fun TextBones(modifier: Modifier = Modifier, seed: Int = 0) {
    Column(modifier, verticalArrangement = Arrangement.spacedBy(9.dp)) {
        Bone(Modifier.fillMaxWidth(0.62f - (seed * 7 % 5) * 0.055f).height(12.dp))
        Bone(Modifier.fillMaxWidth(0.4f - (seed * 3 % 4) * 0.04f).height(10.dp))
    }
}

// The desktop's #ffffff0e block and #ffffff16 band.
private val BASE = Color(0x0EFFFFFF)
private val LIGHT = Color(0x16FFFFFF)

/** A line of text's bone: as tall as the letters, in a box as tall as the
 *  line, so the lines under it sit where the text's will. */
@Composable
internal fun TextBone(width: Dp, line: Dp, modifier: Modifier = Modifier) {
    Box(modifier.height(line), contentAlignment = Alignment.CenterStart) {
        Bone(Modifier.widthIn(max = width).fillMaxWidth().height(line * 0.62f))
    }
}

/** A HeroIcon's bone: its glyph's size, in its 48dp place. */
@Composable
private fun IconBone() {
    Box(Modifier.size(48.dp), contentAlignment = Alignment.Center) {
        Bone(Modifier.size(26.dp), CircleShape)
    }
}
