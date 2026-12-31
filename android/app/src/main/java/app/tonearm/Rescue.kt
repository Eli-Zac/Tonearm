package app.tonearm

import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.ColorFilter
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext

/**
 * Counts the times this version was opened and closed by itself before it
 * had settled. After two in a row the app opens [RescueActivity] instead:
 * one that closes at every start could never fetch the update that mends it.
 */
object StartGuard {
    private const val TWICE = 2
    /** On screen this long, it opened. */
    private const val SETTLED_MS = 20_000L
    private const val AGAIN = "start_again"

    private fun kept(context: Context) = context.getSharedPreferences("start", Context.MODE_PRIVATE)

    /** Asked as the app opens, before anything else. */
    fun closing(activity: ComponentActivity): Boolean {
        val kept = kept(activity)
        val before = when {
            // From the page's Try again: once more, then the page is back.
            activity.intent.getBooleanExtra(AGAIN, false) -> TWICE - 1
            kept.getInt("version", 0) != BuildConfig.VERSION_CODE -> 0
            else -> kept.getInt("closed", 0)
        }
        activity.intent.removeExtra(AGAIN)
        if (before >= TWICE) return true
        // On the disk before what may close it runs.
        kept.edit().putInt("version", BuildConfig.VERSION_CODE).putInt("closed", before + 1).commit()
        val app = activity.applicationContext
        Handler(Looper.getMainLooper()).postDelayed({ opened(app) }, SETTLED_MS)
        return false
    }

    /** It settled, or was left by hand. */
    fun opened(context: Context) = kept(context).edit().putInt("closed", 0).apply()

    fun tryAgain(context: Context) = context.startActivity(
        Intent(context, MainActivity::class.java).putExtra(AGAIN, true).addFlags(Intent.FLAG_ACTIVITY_CLEAR_TOP),
    )
}

/** Android's answer to an install begun on [RescueActivity], in its process. */
class RescueInstallResult : InstallResult()

/** In place of an app that keeps closing: a way to the version that mends
 *  it, and another try. Nothing of the app's core is started for it. */
class RescueActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        Updater.answers = RescueInstallResult::class.java
        // A download stops once the screen is off, with no service here.
        window.addFlags(android.view.WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
        setContent {
            TonearmTheme {
                RescuePage {
                    StartGuard.tryAgain(this)
                    finish()
                }
            }
        }
    }

    override fun onStart() {
        super.onStart()
        AppVisible.on = true
        Updater.showQuestion(this)
    }

    override fun onStop() {
        AppVisible.on = false
        super.onStop()
    }
}

@Composable
private fun RescuePage(onTryAgain: () -> Unit) {
    val context = androidx.compose.ui.platform.LocalContext.current
    LaunchedEffect(Unit) { withContext(Dispatchers.IO) { Updater.check(context, quiet = false) } }
    val state = Updater.state
    val found = Updater.available
    Box(Modifier.fillMaxSize().background(Tonearm.bg).safeDrawingPadding(), contentAlignment = Alignment.Center) {
        Column(
            Modifier.fillMaxSize().widthIn(max = 480.dp).padding(24.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
        ) {
            Column(
                Modifier.weight(1f),
                verticalArrangement = Arrangement.spacedBy(12.dp, Alignment.CenterVertically),
                horizontalAlignment = Alignment.CenterHorizontally,
            ) {
                Image(painterResource(R.drawable.logo_tonearm), null, Modifier.size(64.dp).padding(bottom = 8.dp),
                    colorFilter = ColorFilter.tint(Tonearm.accent))
                Title("Tonearm keeps closing", size = 24.sp, weight = FontWeight.Bold, lines = 2)
                RescueText("It closed by itself twice as it opened. Your music and settings are still here.")
                RescueText(
                    when {
                        !BuildConfig.SELF_UPDATES -> "A newer version on Google Play may fix it."
                        found != null && (state is Updater.State.Idle || state is Updater.State.Ready) -> "Tonearm $found is out, and may fix it."
                        state is Updater.State.Idle && Updater.upToDate -> "There is no newer version yet."
                        else -> updateStatus()
                    },
                )
            }
            // The first button's room is kept, so nothing moves as it comes.
            Box(Modifier.fillMaxWidth().height(48.dp), contentAlignment = Alignment.Center) {
                val size = if (Updater.size > 0 && state !is Updater.State.Ready) " • ${megabytes(Updater.size)}" else ""
                when {
                    !BuildConfig.SELF_UPDATES -> RescueButton("Open Google Play", primary = true) {
                        runCatching { context.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse("market://details?id=${context.packageName}"))) }
                    }
                    state.busy -> UpdateBar()
                    found != null -> RescueButton(if (state is Updater.State.Failed) "Try the update again" else "Update now$size", primary = true) {
                        Updater.start(context, install = true)
                    }
                    state is Updater.State.Failed -> RescueButton("Look for an update again", primary = true) {
                        Thread { Updater.check(context, quiet = false) }.start()
                    }
                }
            }
            Box(Modifier.padding(top = 12.dp)) { RescueButton("Try again", primary = false, onClick = onTryAgain) }
        }
    }
}

@Composable
private fun RescueButton(text: String, primary: Boolean, onClick: () -> Unit) =
    PillButton(text, primary = primary, tall = true, modifier = Modifier.fillMaxWidth(), onClick = onClick)

@Composable
private fun RescueText(text: String) = Text(
    text, color = Tonearm.dim, fontFamily = Tonearm.font, fontSize = 16.sp, lineHeight = 21.sp,
    textAlign = androidx.compose.ui.text.style.TextAlign.Center,
)
