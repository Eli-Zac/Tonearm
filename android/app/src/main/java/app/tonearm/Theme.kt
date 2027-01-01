package app.tonearm

import androidx.compose.foundation.layout.size
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.darkColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Shadow
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.Font
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.em

/** The desktop app's look, from `Theme` in ui/look.slint. The base colours
 *  come from assets/icons/icons.json (Palette), which both apps read; keep
 *  the rest the same as the desktop's. */
object Tonearm {
    /** Every button's shape, with words or an icon, and every chip: corners
     *  a quarter of its height, as the desktop's, so short and tall ones
     *  look the same, but never rounder than a panel's: a menu's big
     *  buttons are as tall as a card. Circles only for what is round itself (a profile
     *  picture, a filled round button). */
    val iconShape = androidx.compose.foundation.shape.RoundedCornerShape(
        object : androidx.compose.foundation.shape.CornerSize {
            override fun toPx(shapeSize: androidx.compose.ui.geometry.Size, density: androidx.compose.ui.unit.Density) =
                minOf(shapeSize.minDimension / 4, with(density) { panel.toPx() })
        },
    )
    val bg = Palette.bg
    val island = Color(0xFF131316)
    val raised = Color(0xFF1C1C21)
    val hover = Color(0x12FFFFFF)
    val line = Color(0x14FFFFFF)
    /** The thin line just inside a picture's edge (`outlined`). */
    val outline = Color(0x26FFFFFF)
    val text = Palette.text
    val dim = Palette.dim
    val faint = Palette.faint
    val accent = Palette.accent
    /** Every button with words on it, as the desktop's Theme.button-radius.
     *  Icon-only buttons stay round. */
    val button = 10.dp
    /** A panel's corners: cards, tiles, dialogs and the sheets' tops, as the
     *  desktop's cards and pop-ups. */
    val panel = 12.dp

    // Every shape in the app, by what it is for. Nothing outside this file
    // writes its own corners: the build's checkShapes task fails on one, so
    // two buttons can't end up looking different.

    /** Big tiles: the mini player, mood tiles, cover cards, quick picks. */
    val tileShape = androidx.compose.foundation.shape.RoundedCornerShape(panel)
    /** Cards, dialogs, panels and the rows of a choice list. */
    val panelShape = androidx.compose.foundation.shape.RoundedCornerShape(panel)
    /** A sheet rising from the bottom: its top corners. */
    val sheetShape = androidx.compose.foundation.shape.RoundedCornerShape(topStart = panel, topEnd = panel)
    /** The page under a tab's heading, as a panel: Home's top corners. */
    val pageCorner = 18.dp
    val pageShape = androidx.compose.foundation.shape.RoundedCornerShape(topStart = pageCorner, topEnd = pageCorner)
    /** A row tapped in a list or menu (a setting, a search line, a device):
     *  the shape its press shows in. */
    val rowShape = androidx.compose.foundation.shape.RoundedCornerShape(8.dp)
    /** What a swiped row uncovers: rounded where it meets the row, square at
     *  the screen's edge. */
    val swipedRight = androidx.compose.foundation.shape.RoundedCornerShape(topEnd = 8.dp, bottomEnd = 8.dp)
    val swipedLeft = androidx.compose.foundation.shape.RoundedCornerShape(topStart = 8.dp, bottomStart = 8.dp)
    /** Text boxes and the pickers beside them. */
    val fieldShape = androidx.compose.foundation.shape.RoundedCornerShape(button)
    /** Chips, and the shortcut tiles built like them. */
    val chipShape = androidx.compose.foundation.shape.RoundedCornerShape(8.dp)
    /** What is round itself: thin bars and handles, switches, a row of
     *  faces. */
    val barShape = androidx.compose.foundation.shape.RoundedCornerShape(percent = 50)
    /** A small label on a row: the key, "was 4", Explicit. */
    val tagShape = androidx.compose.foundation.shape.RoundedCornerShape(percent = 25)
    /** A loading placeholder for a line of text. */
    val textBone = androidx.compose.foundation.shape.RoundedCornerShape(percent = 30)

    /**
     * A cover's corners, by its size: small covers small corners. The Windows
     * build's Theme.cover-corner has the same steps, or this build stops.
     */
    fun artShape(size: Dp) = androidx.compose.foundation.shape.RoundedCornerShape(
        when {
            size < 40.dp -> 4.dp
            size < 48.dp -> 6.dp
            size < 100.dp -> 8.dp
            else -> panel
        },
    )

    /** Font features that make every digit as wide: for a number that changes
     *  where it stands or has others under it. `figures` on a `Text` sets it;
     *  numbers among words keep their own widths. */
    const val figures = "tnum"

    val font = FontFamily(
        Font(R.font.figtree_regular, FontWeight.Normal),
        Font(R.font.figtree_medium, FontWeight.Medium),
        Font(R.font.figtree_semibold, FontWeight.SemiBold),
        Font(R.font.figtree_bold, FontWeight.Bold),
        Font(R.font.figtree_extrabold, FontWeight.ExtraBold),
    )
}

/** One of the Icons glyphs at its role's size and in its tone's colour
 *  (assets/icons/icons.json): the one place the icon font is set, so an
 *  icon looks the same wherever it shows. Sized in dp, so the phone's font
 *  size leaves icons as they are. */
@Composable
fun Icon(
    glyph: String,
    modifier: Modifier = Modifier,
    role: IconRole = IconRole.Control,
    tone: IconTone = IconTone.Strong,
    filled: Boolean = false,
    shadow: Shadow? = null,
) = Glyph(glyph, role.size, modifier.coming(corner = ICON_BONE), tone.color, filled, shadow)

/** The corners of an icon's bone, which is just where the icon will be. */
internal val ICON_BONE = 6.dp

/** A glyph drawn as part of a picture, as a placeholder's: sized from the
 *  picture, `box` across, rather than by a role. */
@Composable
fun ArtGlyph(glyph: String, box: Dp, modifier: Modifier = Modifier, tone: IconTone = IconTone.Strong, filled: Boolean = false) {
    Glyph(glyph, box * 0.4f, modifier, tone.color, filled, null)
}

/** What a screen reader says for the icons that stand alone as buttons.
 *  Null for the rest, which have words beside them. */
private fun spoken(glyph: String): String? = when (glyph) {
    Icons.back, Icons.left -> "Back"
    Icons.close -> "Close"
    Icons.dots -> "More"
    Icons.play -> "Play"
    Icons.pause -> "Pause"
    Icons.rewind -> "Previous"
    Icons.fastForward -> "Next"
    Icons.shuffle -> "Shuffle"
    Icons.sparkle -> "Smart shuffle"
    Icons.repeat -> "Repeat"
    Icons.repeatOne -> "Repeat one"
    Icons.moon -> "Sleep timer"
    Icons.lyrics -> "Lyrics"
    Icons.queue -> "Queue"
    else -> null
}

@Composable
private fun Glyph(glyph: String, size: Dp, modifier: Modifier, color: Color, filled: Boolean, shadow: Shadow?) {
    val sp = with(LocalDensity.current) { size.toSp() }
    Text(
        glyph,
        modifier = modifier.clearAndSetSemantics { spoken(glyph)?.let { contentDescription = it } },
        style = TextStyle(
            fontFamily = if (filled) Icons.fill else Icons.regular,
            fontSize = sp,
            color = color,
            lineHeight = sp,
            shadow = shadow,
        ),
    )
}

@Composable
fun TonearmTheme(content: @Composable () -> Unit) {
    val type = MaterialTheme.typography
    MaterialTheme(
        colorScheme = darkColorScheme(
            primary = Tonearm.accent,
            background = Tonearm.bg,
            surface = Tonearm.bg,
            surfaceVariant = Tonearm.island,
            onBackground = Tonearm.text,
            onSurface = Tonearm.text,
            onSurfaceVariant = Tonearm.dim,
            outline = Tonearm.line,
        ),
        // Material gives these a fixed line height (24sp, 20sp), which any
        // Text that only sets its size keeps: small text wrapped with wide
        // gaps. In ems it follows the size, as `Dim` does.
        typography = type.copy(
            bodyLarge = type.bodyLarge.copy(fontFamily = Tonearm.font, lineHeight = 1.3.em),
            bodyMedium = type.bodyMedium.copy(fontFamily = Tonearm.font, lineHeight = 1.3.em),
            bodySmall = type.bodySmall.copy(fontFamily = Tonearm.font, lineHeight = 1.3.em),
            titleMedium = type.titleMedium.copy(fontFamily = Tonearm.font),
            labelLarge = type.labelLarge.copy(fontFamily = Tonearm.font),
        ),
        content = content,
    )
}
