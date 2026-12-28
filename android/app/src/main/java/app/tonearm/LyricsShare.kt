package app.tonearm

import android.content.Context
import android.graphics.Bitmap
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.text.BasicText
import androidx.compose.foundation.text.TextAutoSize
import androidx.compose.material3.Icon as VectorIcon
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.TransformOrigin
import androidx.compose.ui.graphics.asAndroidBitmap
import androidx.compose.ui.graphics.layer.GraphicsLayer
import androidx.compose.ui.graphics.layer.drawLayer
import androidx.compose.ui.graphics.rememberGraphicsLayer
import androidx.compose.ui.layout.layout
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.text.ParagraphStyle
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.Constraints
import androidx.compose.ui.unit.Density
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.em
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import java.io.File
import uniffi.tonearm_android.LinesPicked
import uniffi.tonearm_android.pickLines

/** The song and lines the Share lyrics sheet is open for. */
class LyricsToShare(
    val title: String,
    val artist: String,
    val cover: String?,
    val lines: List<String>,
    /** The one of [lines] picked at first. */
    val first: Int,
)

/** App shows the sheet while [open] is set. */
object LyricsShare {
    var open by mutableStateOf<LyricsToShare?>(null)
}

/** The picture's size, in its own pixels: a portrait post's. */
private const val WIDTH = 1080
private const val HEIGHT = 1350
private const val PIXELS_PER_DP = 3f

/** Pick lines of the song, and share them as a picture. */
@Composable
fun LyricsShareSheet(song: LyricsToShare, onToast: (String) -> Unit, onClose: () -> Unit) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val picture = rememberGraphicsLayer()
    var picked by remember(song) { mutableStateOf(LinesPicked(song.first.toUInt(), song.first.toUInt() + 1u)) }
    var sharing by remember(song) { mutableStateOf(false) }
    // A small phone, or one on its side, has room for less of each.
    val screen = LocalConfiguration.current.screenHeightDp
    val low = screen < 480
    Column(
        Modifier.fillMaxWidth().clip(Tonearm.sheetShape).background(Tonearm.raised).navigationBarsPadding()
            .padding(top = 10.dp, bottom = 16.dp),
    ) {
        GrabBar(Modifier.align(Alignment.CenterHorizontally))
        Title("Share lyrics", size = 20.sp, weight = FontWeight.Bold, modifier = Modifier.padding(start = 20.dp, top = 14.dp, bottom = 14.dp))
        Box(Modifier.align(Alignment.CenterHorizontally).clip(Tonearm.panelShape)) {
            Picture(picture, shownHeight = if (low) 120.dp else if (screen < 720) 240.dp else 340.dp) {
                LyricsCard(song, song.lines.subList(picked.start.toInt(), picked.end.toInt()))
            }
        }
        val list = rememberLazyListState(initialFirstVisibleItemIndex = (song.first - 1).coerceAtLeast(0))
        // Gives way to the Share button where both don't fit.
        LazyColumn(Modifier.weight(1f, fill = false).fillMaxWidth().padding(vertical = 14.dp).heightIn(max = if (low) 96.dp else 200.dp), state = list) {
            itemsIndexed(song.lines) { i, line ->
                val on = i.toUInt() in picked.start until picked.end
                Row(
                    Modifier.fillMaxWidth().padding(horizontal = 8.dp).clip(Tonearm.rowShape)
                        .clickable { picked = pickLines(picked, i.toUInt()) }
                        .heightIn(min = 44.dp).padding(horizontal = 12.dp, vertical = 8.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Title(line, size = 16.sp, color = if (on) Tonearm.text else Tonearm.dim, lines = 3, modifier = Modifier.weight(1f).padding(end = 12.dp))
                    SaveCircle(on, plus = false, tone = IconTone.Idle)
                }
            }
        }
        PillButton("Share", primary = true, tall = true, enabled = !sharing, modifier = Modifier.fillMaxWidth().padding(horizontal = 20.dp)) {
            sharing = true
            scope.launch {
                try {
                    val bitmap = picture.toImageBitmap().asAndroidBitmap()
                    TransitionShare.sendPicture(context, withContext(Dispatchers.IO) { save(context, bitmap) }, "Share lyrics")
                    onClose()
                } catch (e: Exception) {
                    android.util.Log.w("Tonearm", "lyrics not shared", e)
                    onToast("Couldn't make the picture")
                }
                sharing = false
            }
        }
    }
}

private fun save(context: Context, bitmap: Bitmap): File {
    val file = File(context.cacheDir, "share/lyrics.png")
    file.parentFile?.mkdirs()
    // False when it couldn't be written whole, as with a full storage.
    check(file.outputStream().use { bitmap.compress(Bitmap.CompressFormat.PNG, 100, it) })
    return file
}

/** [content] at the picture's own size whatever the phone's, kept in
 *  [layer] as it is drawn, and shown [shownHeight] tall. */
@Composable
private fun Picture(layer: GraphicsLayer, shownHeight: Dp, content: @Composable () -> Unit) {
    Box(
        Modifier
            .layout { measurable, _ ->
                val placeable = measurable.measure(Constraints.fixed(WIDTH, HEIGHT))
                val scale = shownHeight.toPx() / HEIGHT
                layout((WIDTH * scale).toInt(), (HEIGHT * scale).toInt()) {
                    placeable.placeWithLayer(0, 0) {
                        scaleX = scale
                        scaleY = scale
                        transformOrigin = TransformOrigin(0f, 0f)
                    }
                }
            }
            .drawWithContent {
                layer.record { this@drawWithContent.drawContent() }
                drawLayer(layer)
            },
    ) {
        CompositionLocalProvider(LocalDensity provides Density(PIXELS_PER_DP, 1f), content = content)
    }
}

/** The picture: the lines over the cover's colours, as Now playing's. */
@Composable
private fun LyricsCard(song: LyricsToShare, lines: List<String>) {
    Box(Modifier.fillMaxSize()) {
        FlowingBackdrop(song.cover, Modifier.fillMaxSize())
        Column(Modifier.fillMaxSize().padding(28.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Art(song.cover, 56.dp)
                Column(Modifier.weight(1f).padding(start = 14.dp)) {
                    Title(song.title, size = 18.sp, weight = FontWeight.Bold)
                    Title(song.artist, size = 15.sp, color = SOFT, weight = FontWeight.Medium, modifier = Modifier.padding(top = 2.dp))
                }
            }
            Box(Modifier.weight(1f).fillMaxWidth().padding(vertical = 20.dp), contentAlignment = Alignment.CenterStart) {
                BasicText(
                    // A small gap, so a line that wraps still reads as one.
                    buildAnnotatedString {
                        lines.forEachIndexed { i, line ->
                            if (i > 0) withStyle(ParagraphStyle(lineHeight = 0.4.em)) { append(" ") }
                            withStyle(ParagraphStyle(lineHeight = 1.25.em)) { append(line) }
                        }
                    },
                    style = TextStyle(color = Color.White, fontFamily = Tonearm.font, fontWeight = FontWeight.Bold),
                    autoSize = TextAutoSize.StepBased(minFontSize = 12.sp, maxFontSize = 32.sp, stepSize = 1.sp),
                )
            }
            Row(verticalAlignment = Alignment.CenterVertically) {
                VectorIcon(painterResource(R.drawable.logo_bars), null, Modifier.size(18.dp), tint = SOFT)
                Title("Tonearm", size = 15.sp, color = SOFT, modifier = Modifier.padding(start = 8.dp))
            }
        }
    }
}

private val SOFT = Color(0xCCFFFFFF)
