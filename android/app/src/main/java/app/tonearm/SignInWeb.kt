package app.tonearm

import android.annotation.SuppressLint
import android.graphics.Bitmap
import android.webkit.CookieManager
import android.webkit.WebView
import android.webkit.WebViewClient
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.viewinterop.AndroidView
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.withContext
import uniffi.tonearm_android.Tonearm as Core

/** Google's sign in, going on to YouTube Music once signed in. */
private const val YOUTUBE_SIGN_IN =
    "https://accounts.google.com/ServiceLogin?ltmpl=music&service=youtube&passive=true" +
        "&continue=https%3A%2F%2Fmusic.youtube.com%2F"
private const val YOUTUBE_MUSIC = "https://music.youtube.com"

private const val SPOTIFY_SIGN_IN = "https://accounts.spotify.com/en/login?continue=https%3A%2F%2Fopen.spotify.com%2F"
private const val SPOTIFY_WEB = "https://open.spotify.com"

/**
 * YouTube Music's sign in, in a web view: once the page holds a signed-in
 * cookie for music.youtube.com, the core signs in with it (and checks the
 * account), and this goes back to the account page. The cookie is kept by
 * the core alone; the web view's own copy is cleared after.
 */
@Composable
fun YouTubeSignIn(core: Core, onBack: () -> Unit, onToast: (String) -> Unit) {
    SignInWeb(
        title = "Sign in to YouTube Music",
        start = YOUTUBE_SIGN_IN,
        cookiesOf = YOUTUBE_MUSIC,
        // Signed in only once on music.youtube.com itself: Google's pages
        // set SAPISID a step before YouTube Music has its own.
        ready = { url, cookies -> url.startsWith(YOUTUBE_MUSIC) && core.isSignInCookie(cookies) },
        // Google can stop on one of its own pages after signing in (such as
        // the account's security tips): once it has, go on to YouTube Music.
        onward = { url ->
            val google = CookieManager.getInstance().getCookie("https://www.google.com") ?: ""
            val signedIn = google.split(';').any { it.trim().startsWith("SAPISID=") }
            val host = runCatching { android.net.Uri.parse(url).host }.getOrNull() ?: ""
            if (signedIn && host != "accounts.google.com" && !url.startsWith(YOUTUBE_MUSIC)) YOUTUBE_MUSIC else null
        },
        accept = { cookies ->
            if (core.signIn(cookies)) {
                Prefs.accountNote = ""
                val name = core.account()?.name
                if (name != null) "Signed in as $name" else "Signed in"
            } else {
                Prefs.accountNote = "YouTube Music did not accept that sign in. Try again."
                null
            }
        },
        onBack = onBack,
        onToast = onToast,
    )
}

/** Spotify's web sign in, for its sp_dc cookie, which the desktop has
 *  copied from a browser by hand. */
@Composable
fun SpotifySignIn(core: Core, onBack: () -> Unit, onToast: (String) -> Unit) {
    SignInWeb(
        title = "Sign in to Spotify",
        start = SPOTIFY_SIGN_IN,
        cookiesOf = SPOTIFY_WEB,
        ready = { _, cookies -> cookies.split(';').any { it.trim().startsWith("sp_dc=") } },
        accept = { cookies ->
            if (core.spotifySignIn(cookies)) {
                "Spotify sign in connected"
            } else {
                null
            }
        },
        onBack = onBack,
        onToast = onToast,
    )
}

@SuppressLint("SetJavaScriptEnabled")
@Composable
private fun SignInWeb(
    title: String,
    start: String,
    cookiesOf: String,
    ready: (url: String, cookies: String) -> Boolean,
    /** Where to go when the sign in is done but the page has wandered off. */
    onward: (url: String) -> String? = { null },
    /** Signs in with the cookies, off the main thread: what to say, or
     *  null when it didn't take. */
    accept: (String) -> String?,
    onBack: () -> Unit,
    onToast: (String) -> Unit,
) {
    var url by remember { mutableStateOf("") }
    var checking by remember { mutableStateOf(false) }
    var done by remember { mutableStateOf(false) }
    var web by remember { mutableStateOf<WebView?>(null) }
    // The page itself couldn't be reached.
    var failed by remember { mutableStateOf(false) }
    // Refused for its date: the phone's clock is wrong.
    var clockWrong by remember { mutableStateOf(false) }
    // Something of a page has been drawn.
    var drawn by remember { mutableStateOf(false) }
    val retry = { failed = false; clockWrong = false; web?.loadUrl(url.ifEmpty { start }); Unit }
    RetryOnline(failed) { retry() }
    // The page is watched as it goes, and every second, since sign ins
    // finish through scripts as much as through page loads.
    LaunchedEffect(Unit) {
        // Seconds the page has sat somewhere it should move on from: two,
        // so a redirect already on its way isn't cut short.
        var stuck = 0
        while (!done) {
            delay(1000)
            val next = onward(url)
            stuck = if (next != null) stuck + 1 else 0
            if (next != null && stuck >= 2) {
                stuck = 0
                web?.loadUrl(next)
                continue
            }
            val cookies = CookieManager.getInstance().getCookie(cookiesOf) ?: continue
            if (checking || !ready(url, cookies)) continue
            checking = true
            val said = withContext(Dispatchers.IO) { runCatching { accept(cookies) } }
            checking = false
            done = true
            said.onSuccess {
                if (it != null) {
                    forgetPages()
                    Prefs.changed()
                    onToast(it)
                }
            }.onFailure { onToast(failureText(it.message, "That sign in didn't work. Try again.")) }
            onBack()
        }
    }
    // The core has its own copy; the web view keeps none.
    DisposableEffect(Unit) {
        onDispose {
            CookieManager.getInstance().removeAllCookies(null)
            CookieManager.getInstance().flush()
        }
    }
    Column(Modifier.fillMaxSize().background(Tonearm.bg).statusBarsPadding()
        .windowInsetsPadding(WindowInsets.ime.union(WindowInsets(bottom = LocalUnderPlayer.current)))) {
        Row(Modifier.fillMaxWidth().height(56.dp), verticalAlignment = Alignment.CenterVertically) {
            Box(Modifier.size(56.dp)) { BackButtonInline(onBack) }
            Title(title, size = 18.sp, weight = FontWeight.Bold, modifier = Modifier.weight(1f))
            // Keeps its room while the sign in is checked.
            Box(Modifier.width(64.dp).padding(end = 16.dp), contentAlignment = Alignment.CenterEnd) {
                if (checking) Dim("Checking", 13.sp)
            }
        }
        // Clipped: until its page draws, a web view paints its background
        // over the header too.
        Box(Modifier.fillMaxWidth().weight(1f).clipToBounds()) {
        AndroidView(
            modifier = Modifier.fillMaxSize(),
            factory = { context ->
                // A fresh sign in each time, not the last one's.
                CookieManager.getInstance().removeAllCookies(null)
                WebView(context).apply {
                    // Compose gives a bare view WRAP_CONTENT, which can leave the
                    // page a layout height of zero: Spotify's, sized off
                    // height: 100%, then draws nothing.
                    layoutParams = android.view.ViewGroup.LayoutParams(
                        android.view.ViewGroup.LayoutParams.MATCH_PARENT,
                        android.view.ViewGroup.LayoutParams.MATCH_PARENT,
                    )
                    settings.javaScriptEnabled = true
                    settings.domStorageEnabled = true
                    // Google turns embedded web views away; without the web
                    // view marks it is the phone's own Chrome to them.
                    settings.userAgentString = settings.userAgentString
                        .replace("; wv", "")
                        .replace(Regex("Version/\\S+ "), "")
                    CookieManager.getInstance().setAcceptCookie(true)
                    CookieManager.getInstance().setAcceptThirdPartyCookies(this, true)
                    setBackgroundColor(android.graphics.Color.rgb(8, 8, 10))
                    webViewClient = object : WebViewClient() {
                        override fun onPageStarted(view: WebView, address: String, favicon: Bitmap?) {
                            url = address
                        }
                        override fun onReceivedError(view: WebView, request: android.webkit.WebResourceRequest, error: android.webkit.WebResourceError) {
                            if (request.isForMainFrame) failed = true
                        }
                        // Certificate errors come here alone.
                        override fun onReceivedSslError(view: WebView, handler: android.webkit.SslErrorHandler, error: android.net.http.SslError) {
                            handler.cancel()
                            // One of a picture or a script: the page goes on.
                            if (drawn) return
                            clockWrong = error.primaryError in listOf(android.net.http.SslError.SSL_DATE_INVALID, android.net.http.SslError.SSL_EXPIRED, android.net.http.SslError.SSL_NOTYETVALID)
                            failed = true
                        }
                        override fun onPageCommitVisible(view: WebView, address: String) {
                            drawn = true
                        }
                        override fun onPageFinished(view: WebView, address: String) {
                            url = address
                        }
                    }
                    // The page's own console, in logcat under TonearmWeb.
                    webChromeClient = object : android.webkit.WebChromeClient() {
                        override fun onConsoleMessage(m: android.webkit.ConsoleMessage): Boolean {
                            android.util.Log.d("TonearmWeb", "${m.messageLevel()} ${m.message()} @ ${m.sourceId()}:${m.lineNumber()}")
                            return true
                        }
                    }
                    loadUrl(start)
                    web = this
                }
            },
            onRelease = { web = null; it.destroy() },
        )
        if (!drawn && !failed) Loading()
        // Over the browser's own error page.
        if (failed) FailedNote(
            if (clockWrong) "Couldn't open the sign in page. Check that your phone's date and time are right."
            else failureText(null, "Couldn't open the sign in page. Check your internet connection."),
            Modifier.fillMaxSize().background(Tonearm.bg), retry,
        )
        }
    }
}

@Composable
private fun BackButtonInline(onBack: () -> Unit) {
    Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
        Box(
            Modifier.size(40.dp).clip(Tonearm.iconShape)
                .background(androidx.compose.ui.graphics.Color(0x14FFFFFF))
                .clickable(onClick = onBack),
            contentAlignment = Alignment.Center,
        ) { Icon(Icons.back, role = IconRole.Nav) }
    }
}
