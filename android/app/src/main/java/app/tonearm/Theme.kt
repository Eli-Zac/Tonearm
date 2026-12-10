package app.tonearm

import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.darkColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.Font
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.TextUnit
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.em
import androidx.compose.ui.unit.sp

/** The desktop app's look, from `Theme` in ui/app.slint. Keep the two the
 *  same: change a colour there, change it here. */
object Tonearm {
    /** Every button's shape, with words or an icon, and every chip: corners
     *  a quarter of its height, as the desktop's, so short and tall ones
     *  look the same. Circles only for what is round itself (a profile
     *  picture, a filled round button). */
    val iconShape = androidx.compose.foundation.shape.RoundedCornerShape(percent = 25)
    val bg = Color(0xFF08080A)
    val island = Color(0xFF131316)
    val raised = Color(0xFF1C1C21)
    val hover = Color(0x12FFFFFF)
    val line = Color(0x14FFFFFF)
    val text = Color(0xFFF5F5F7)
    val dim = Color(0xFF9C9CA6)
    val faint = Color(0x59FFFFFF)
    val accent = Color(0xFFFF4F6D)
    val radius = 14.dp
    /** Every button with words on it, as the desktop's Theme.button-radius.
     *  Icon-only buttons stay round. */
    val button = 10.dp
    /** A panel's corners: cards, dialogs and the sheets' tops, as the
     *  desktop's cards and pop-ups. */
    val panel = 12.dp

    // Every shape in the app, by what it is for. Nothing outside this file
    // writes its own corners: the build's checkShapes task fails on one, so
    // two buttons can't end up looking different.

    /** Big tiles: the mini player, mood tiles, cover cards, quick picks. */
    val tileShape = androidx.compose.foundation.shape.RoundedCornerShape(radius)
    /** Cards, dialogs, panels and the rows of a choice list. */
    val panelShape = androidx.compose.foundation.shape.RoundedCornerShape(panel)
    /** A sheet rising from the bottom: its top corners. */
    val sheetShape = androidx.compose.foundation.shape.RoundedCornerShape(topStart = panel, topEnd = panel)
    /** A row tapped in a list or menu (a setting, a search line, a device):
     *  the shape its press shows in. */
    val rowShape = androidx.compose.foundation.shape.RoundedCornerShape(8.dp)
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

    /** A cover's corners, by its size: small covers small corners. */
    fun artShape(size: Dp) = androidx.compose.foundation.shape.RoundedCornerShape(
        when {
            size < 40.dp -> 4.dp
            size < 60.dp -> 6.dp
            size < 100.dp -> 8.dp
            else -> 12.dp
        },
    )

    val font = FontFamily(
        Font(R.font.figtree_regular, FontWeight.Normal),
        Font(R.font.figtree_medium, FontWeight.Medium),
        Font(R.font.figtree_semibold, FontWeight.SemiBold),
        Font(R.font.figtree_bold, FontWeight.Bold),
        Font(R.font.figtree_extrabold, FontWeight.ExtraBold),
    )
}

/** Phosphor icons, the desktop's own font files and code points (`Icons`
 *  in ui/app.slint). Only the glyphs the desktop uses are in the fonts. */
object Icons {
    val regular = FontFamily(Font(R.font.phosphor))
    val fill = FontFamily(Font(R.font.phosphor_fill))

    const val play = ""
    const val pause = ""
    const val prev = ""
    const val next = ""
    const val shuffle = ""
    const val repeat = ""
    const val repeatOne = ""
    const val heart = ""
    const val home = ""
    const val explore = ""
    const val library = ""
    const val search = ""
    const val back = ""
    const val down = ""
    const val queue = ""
    const val lyrics = ""
    const val dots = ""
    const val radio = ""
    const val nowPlaying = ""
    const val playNext = ""
    const val addQueue = ""
    const val artist = ""
    const val album = ""
    /** Filled only: the transport's skip buttons, two triangles each way. */
    const val rewind = ""
    const val fastForward = ""
    const val open = ""
    const val trash = ""
    const val download = ""
    const val recent = ""
    const val settings = "\ue270"
    /** Edit playlist: Phosphor's pencil-simple, added to the cut-down font. */
    const val edit = "\ue3b4"
    const val right = "\ue13a"
    /** A page's back button: a thin chevron. */
    const val chevronLeft = "\ue138"
    const val speakerHigh = "\ue44a"
    // A puzzle piece: the apps Tonearm plugs into.
    const val connections = "\ue596"
    const val sparkle = "\ue6a2"
    /** For the toasts: done, a problem, a copied link, undone. */
    const val checkCircle = "\ue184"
    const val warningCircle = "\ue4e2"
    const val link = "\ue2e2"
    const val undo = "\ue038"
    /** The sleep timer. */
    const val moon = "\ue330"
    /** Quick access: pin and unpin. */
    const val pin = "\ue3e2"
    /** Fill only: a phone and a computer, for the Tonearm account's devices. */
    const val mobile = "\ue1e0"
    const val desktop = "\ue560"
}

@Composable
fun Icon(
    glyph: String,
    modifier: Modifier = Modifier,
    size: TextUnit = 22.sp,
    color: Color = Tonearm.text,
    filled: Boolean = false,
) {
    Text(
        glyph,
        modifier = modifier,
        style = TextStyle(
            fontFamily = if (filled) Icons.fill else Icons.regular,
            fontSize = size,
            color = color,
            lineHeight = size,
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
