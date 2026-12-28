package app.tonearm

import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.BroadcastReceiver
import androidx.activity.compose.BackHandler
import android.content.Context
import android.content.Intent
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.os.Build
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Text
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.drawscope.scale
import androidx.compose.ui.graphics.vector.PathParser
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.core.app.NotificationCompat
import androidx.core.app.NotificationManagerCompat
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import uniffi.tonearm_android.FriendLine
import uniffi.tonearm_android.FriendPerson
import uniffi.tonearm_android.FriendPopup
import uniffi.tonearm_android.FriendUser
import uniffi.tonearm_android.FriendsView
import uniffi.tonearm_android.Tonearm as Core

// Friends (docs/friends.md): Friend activity, laid out after Spotify's
// Listening activity, Add friend, the profile, Party invites and asks, and
// their popups and notifications. The bookkeeping is the core's
// (crates/tonearm-android/src/friends.rs); this draws it.

const val FRIENDS_ROUTE = "tonearm:friends"

/** A friend link that opened the app, until Friends has looked it up. */
object FriendLinks {
    var pending by mutableStateOf<String?>(null)
    /** Friends should open (a notification was tapped, or a friend link). */
    var open by mutableStateOf(false)

    /** A link for Friends that opened the app: `tonearm://friend/<name>` or
     *  the web one opens Add friend on them; `tonearm://friends` opens
     *  Friends; `tonearm://friends/answer?id=…&yes=1` is a notification's
     *  Join, answered here as it needs the app. True when it was one. */
    fun take(core: Core, link: String): Boolean {
        val uri = android.net.Uri.parse(link)
        if (uri.scheme == "tonearm" && uri.host == "friends") {
            val id = uri.getQueryParameter("id")
            if (uri.path == "/answer" && id != null) {
                val yes = uri.getQueryParameter("yes") == "1"
                CoroutineScope(Dispatchers.IO).launch {
                    runCatching { core.friendsAnswer(id, yes) }.getOrNull()?.join?.let { joining ->
                        core.partyCodeFrom(joining)?.let { code -> withContext(Dispatchers.Main) { PartyLinks.pending = code } }
                    }
                }
            } else {
                open = true
            }
            return true
        }
        val username = core.friendsUsernameFrom(link) ?: return false
        pending = username
        open = true
        return true
    }
}

/** Whether the app is on screen: popups show in it then, else as notifications. */
object AppVisible {
    @Volatile var on = false
}

/** Friends as the core has it, read again whenever it changes. */
@Composable
fun rememberFriends(core: Core): FriendsView? {
    var view by remember { mutableStateOf<FriendsView?>(null) }
    LaunchedEffect(core) {
        var seen: ULong? = null
        while (true) {
            val version = withContext(Dispatchers.IO) { core.friendsVersion() }
            if (version != seen) {
                seen = version
                view = withContext(Dispatchers.IO) { core.friendsView() }
            }
            delay(500)
        }
    }
    return view
}

/** Friends' button: two people, drawn, as the icon font has no such glyph. */
@Composable
fun FriendsIcon(size: Dp, color: Color) {
    val path = remember {
        PathParser().parsePathString(
            "M 12.6 8 A 3.6 3.6 0 1 1 5.4 8 A 3.6 3.6 0 1 1 12.6 8 Z M 2 20 C 2 15.6 5.1 13.5 9 13.5 C 12.9 13.5 16 15.6 16 20 Z " +
                "M 19.6 7.5 A 3 3 0 1 1 13.6 7.5 A 3 3 0 1 1 19.6 7.5 Z M 17.5 20 C 17.5 16.8 16.4 14.6 14.6 13.4 C 15.3 13.1 16 13 16.6 13 C 19.8 13 22 15 22 20 Z",
        ).toPath()
    }
    Canvas(Modifier.size(size)) {
        scale(this.size.width / 24f, pivot = androidx.compose.ui.geometry.Offset.Zero) { drawPath(path, color) }
    }
}

/** A person's picture, or their first letter on a plain circle. */
@Composable
fun Face(person: FriendPerson, size: Dp) {
    if (person.picture.isNotEmpty()) {
        Art(person.picture, size, CircleShape)
    } else {
        Box(Modifier.size(size).clip(CircleShape).background(Color(0x1CFFFFFF)), contentAlignment = Alignment.Center) {
            Text(person.letter, color = Tonearm.text, fontFamily = Tonearm.font, fontWeight = FontWeight.Bold, fontSize = (size.value * 0.42f).sp)
        }
    }
}

/** Runs [work] off the main thread; its text (when there is any) or its error goes to [onToast]. */
private fun CoroutineScope.call(onToast: (String) -> Unit, work: () -> String?) {
    launch {
        val result = withContext(Dispatchers.IO) { runCatching(work) }
        result.fold(
            onSuccess = { it?.takeIf(String::isNotEmpty)?.let(onToast) },
            onFailure = { onToast(it.message?.takeIf(String::isNotBlank) ?: "That didn't work") },
        )
    }
}

/** The YouTube Music picture as a small square JPEG for the profile, under the server's 64 KB. */
internal fun pictureFrom(url: String): ByteArray? = runCatching {
    // Google's picture addresses carry their size ("=s88-c-k…"): ask for a bigger one.
    val big = Regex("=s\\d+").replace(url, "=s256")
    val bytes = java.net.URL(big).openStream().use { it.readBytes() }
    val source = BitmapFactory.decodeByteArray(bytes, 0, bytes.size) ?: return null
    val side = minOf(source.width, source.height)
    val square = Bitmap.createBitmap(source, (source.width - side) / 2, (source.height - side) / 2, side, side)
    for ((px, quality) in listOf(256 to 85, 192 to 75, 128 to 70)) {
        val scaled = Bitmap.createScaledBitmap(square, px, px, true)
        val out = java.io.ByteArrayOutputStream()
        scaled.compress(Bitmap.CompressFormat.JPEG, quality, out)
        if (out.size() <= 64 * 1024) return out.toByteArray()
    }
    null
}.getOrNull()

/**
 * Friend activity: a card to start a Party, friend requests, then each
 * friend's name, how long ago, "Song • Artist", and a line for a Party.
 * Add friend searches usernames and shows this account's link and QR code.
 */
@Composable
fun FriendsScreen(
    core: Core,
    actions: Actions,
    partyUi: PartyUi,
    onOpenSettings: (String) -> Unit,
    onBack: () -> Unit,
    onToast: (String) -> Unit,
) {
    val scope = rememberCoroutineScope()
    val context = LocalContext.current
    val view = rememberFriends(core)
    // Joining, leaving or being let go while this shows.
    remember { partyUi.refresh(core) }
    LaunchedEffect(partyUi) { partyUi.follow(core) }
    var adding by remember { mutableStateOf(false) }
    BackHandler(enabled = adding) { adding = false }
    var query by remember { mutableStateOf("") }
    var results by remember { mutableStateOf<List<FriendUser>>(emptyList()) }
    var cardClosed by remember { mutableStateOf(false) }
    LaunchedEffect(Connection.online) { withContext(Dispatchers.IO) { core.friendsRefresh() } }
    // A friend link opened the app: Add friend, on that person.
    val linked = FriendLinks.pending
    LaunchedEffect(linked) {
        if (linked == null) return@LaunchedEffect
        FriendLinks.pending = null
        adding = true
        query = "@$linked"
    }
    var searched by remember { mutableStateOf<String?>(null) }
    var searchFailed by remember { mutableStateOf<String?>(null) }
    // Read again as requests are sent, taken back and answered.
    val standings = view?.run { listOf(friends.map { it.person.id }.toSet(), requests.map { it.person.id }, outgoing.map { it.person.id }) }
    LaunchedEffect(query, Connection.online, standings) {
        searched = null
        searchFailed = null
        val typed = query.trim()
        if (typed.trimStart('@').length < 2) { results = emptyList(); return@LaunchedEffect }
        delay(250)
        val answer = withContext(Dispatchers.IO) { runCatching { core.friendsSearch(typed) } }
        results = answer.getOrDefault(emptyList())
        searchFailed = answer.exceptionOrNull()?.let { failureText(it.message, "Couldn't search") }
        searched = query
    }
    // Notifications need asking for on Android 13+, the first time Friends is set up.
    val notify = androidx.activity.compose.rememberLauncherForActivityResult(
        androidx.activity.result.contract.ActivityResultContracts.RequestPermission(),
    ) {}
    LaunchedEffect(view?.state) {
        if (view?.state == 3u && Build.VERSION.SDK_INT >= 33 &&
            androidx.core.content.ContextCompat.checkSelfPermission(context, android.Manifest.permission.POST_NOTIFICATIONS) !=
            android.content.pm.PackageManager.PERMISSION_GRANTED
        ) {
            notify.launch(android.Manifest.permission.POST_NOTIFICATIONS)
        }
    }

    val scroll = rememberScrollState()
    Box(Modifier.fillMaxSize()) {
        Column(
            Modifier.fillMaxSize().imePadding().verticalScroll(scroll).statusBarsPadding().padding(top = 48.dp, bottom = 24.dp + LocalUnderPlayer.current),
        ) {
            TabHeading(if (adding) "Add friends" else "Friend activity") {
                if (view?.state == 3u && !adding) {
                    PillButton("Add friend", modifier = Modifier.padding(end = 12.dp)) { adding = true }
                }
            }
            val v = view
            Column(Modifier.padding(horizontal = 16.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                when {
                    v == null || v.state == 1u -> Dim(
                        if (!Connection.online) "You're offline. Your friends show once you're back online."
                        else v?.note?.takeIf { it.isNotEmpty() } ?: "Loading…",
                        14.sp, lines = 3,
                    )
                    v.state == 0u -> {
                        Dim("Sign in to a Tonearm account to add friends, see what they're listening to, and join each other's Parties.", 14.sp, lines = 4)
                        Spacer(Modifier.height(12.dp))
                        PillButton("Tonearm account") { onOpenSettings(SettingsPages.tonearm) }
                    }
                    v.state == 2u -> Setup(core, onToast)
                    adding -> {
                        Field(query, { query = it }, "Search usernames, or paste a friend link")
                        Spacer(Modifier.height(6.dp))
                        results.forEach { user -> UserLine(user, scope, core, onToast) { results = results.map { if (it.person.id == user.person.id) it.copy(standing = 2u) else it } } }
                        if (searched == query && query.trim().trimStart('@').length >= 2 && results.isEmpty()) Dim(searchFailed ?: "No one with that username yet.", 14.sp, lines = 3)
                        if (v.outgoing.isNotEmpty()) {
                            Spacer(Modifier.height(12.dp))
                            Title("Requests sent", size = 13.sp, color = Tonearm.dim)
                            v.outgoing.forEach { UserLine(it, scope, core, onToast) {} }
                        }
                        Spacer(Modifier.height(16.dp))
                        Title("Your friend link", size = 13.sp, color = Tonearm.dim)
                        Spacer(Modifier.height(6.dp))
                        v.me?.let { me -> LinkCard(core, me.person.username, me.link, onToast) }
                    }
                    else -> {
                        if (partyUi.party == null && !cardClosed) {
                            PartyCard(onClose = { cardClosed = true }) {
                                scope.launch {
                                    val name = v.me?.person?.name?.split(" ")?.firstOrNull() ?: android.os.Build.MODEL
                                    val failed = withContext(Dispatchers.IO) { runCatching { core.partyStart(name) } }.exceptionOrNull()
                                    if (failed != null) onToast(failed.message ?: "Couldn't start a Party")
                                    else { partyUi.refresh(core); partyUi.sheet = true }
                                }
                            }
                            Spacer(Modifier.height(8.dp))
                        }
                        if (v.requests.isNotEmpty()) {
                            Title("Friend requests", size = 13.sp, color = Tonearm.dim)
                            v.requests.forEach { UserLine(it, scope, core, onToast) {} }
                            Spacer(Modifier.height(10.dp))
                        }
                        v.friends.forEach { friend ->
                            FriendRow(friend, v.hosting, scope, core, actions, onToast)
                        }
                        if (v.friends.isEmpty() && v.requests.isEmpty()) {
                            Dim("Add friends to see what they're listening to, and to bring them into your Parties.", 14.sp, lines = 3)
                            Spacer(Modifier.height(12.dp))
                            PillButton("Add friend", primary = true) { adding = true }
                        }
                    }
                }
                if (v != null && v.note.isNotEmpty()) {
                    Spacer(Modifier.height(8.dp))
                    Text(v.note, color = Color(0xFFFF8095), fontFamily = Tonearm.font, fontSize = 13.sp)
                }
            }
        }
        StatusBar(scroll.value > 0)
        BackButton { if (adding) adding = false else onBack() }
    }
}

/** The first time: a username and the name friends see, from YouTube Music. */
@Composable
private fun Setup(core: Core, onToast: (String) -> Unit) {
    val scope = rememberCoroutineScope()
    val account = rememberAccount(core)
    val youtube = (account as? AccountState.SignedIn)?.account
    var username by remember(youtube) {
        mutableStateOf(youtube?.handle.orEmpty().trimStart('@').lowercase().filter { it.isLetterOrDigit() || it == '_' || it == '.' }.take(20))
    }
    var name by remember(youtube) { mutableStateOf(youtube?.name.orEmpty()) }
    var busy by remember { mutableStateOf(false) }
    var problem by remember { mutableStateOf("") }
    Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
        Title("Pick a username", size = 16.sp)
        Dim(
            "Friends find you by your username and see what you listen to. Your name and picture start as your YouTube Music ones; change them any time in Settings.",
            14.sp, lines = 5,
        )
        Field(username, { username = it }, "Username: letters, numbers, _ and .")
        Field(name, { name = it }, "Your name")
        Text(problem, color = Color(0xFFFF8095), fontFamily = Tonearm.font, fontSize = 13.sp, modifier = Modifier.heightIn(min = 18.dp))
        PillButton(if (busy) "Saving…" else "Save", primary = true) {
            if (busy) return@PillButton
            core.friendsUsernameProblem(username)?.let { problem = it; return@PillButton }
            busy = true
            problem = ""
            scope.launch {
                val result = withContext(Dispatchers.IO) {
                    runCatching {
                        val picture = youtube?.photo?.takeIf { it.isNotEmpty() }?.let(::pictureFrom)
                        core.friendsCreate(username, name.ifBlank { youtube?.name ?: username }, picture)
                    }
                }
                busy = false
                result.exceptionOrNull()?.let { problem = it.message ?: "Couldn't save" }
            }
        }
    }
}

/** As Spotify asks you to start a Jam: start a Party, then invite friends from their rows. */
@Composable
private fun PartyCard(onClose: () -> Unit, onStart: () -> Unit) {
    Box(Modifier.fillMaxWidth().clip(Tonearm.panelShape).background(Color(0x12FFFFFF)).padding(16.dp)) {
        Column(Modifier.padding(end = 32.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
            Dim("Invite friends to a Party, and listen together from anywhere.", 14.sp, lines = 3)
            PillButton("Start a Party", primary = true, onClick = onStart)
        }
        CloseButton(onClose, Modifier.align(Alignment.TopEnd).offset(x = 10.dp, y = (-10).dp), tone = IconTone.Idle)
    }
}

/** A friend: picture, name, how long ago (bars while they listen),
 *  "Song • Artist" (a tap plays it), and a Party line. */
@Composable
private fun FriendRow(friend: FriendLine, hosting: Boolean, scope: CoroutineScope, core: Core, actions: Actions, onToast: (String) -> Unit) {
    var menu by remember { mutableStateOf(false) }
    var stats by remember { mutableStateOf(false) }
    if (stats) FriendLastfmDialog(core, friend) { stats = false }
    val song = friend.song
    ArtRow(
        friend.person.name,
        when {
            friend.title.isEmpty() -> "Nothing played lately"
            friend.artist.isEmpty() -> friend.title
            else -> "${friend.title} • ${friend.artist}"
        },
        art = { Face(friend.person, 50.dp) },
        modifier = Modifier.clip(Tonearm.rowShape)
            .clickable(enabled = song != null) { song?.let(actions::playItem) }
            .padding(vertical = 8.dp),
        under = {
            val party = friend.party.isNotEmpty()
            if (party || hosting) {
                Spacer(Modifier.height(6.dp))
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Dim(if (party) "Hosting ${friend.party}" else if (friend.beside) "In your Party" else "Not in your Party", 12.sp, modifier = Modifier.weight(1f).padding(end = 8.dp))
                    val done = if (party) friend.asked else friend.invited
                    if (!friend.beside) SmallPill(if (party) (if (friend.asked) "Asked" else "Ask to join") else (if (friend.invited) "Invited" else "Invite"), !done) {
                        if (done) return@SmallPill
                        scope.call(onToast) { if (party) core.friendsAsk(friend.person.id) else core.friendsInvite(friend.person.id) }
                    }
                }
            }
        },
    ) {
        // Listening now: bars; otherwise how long ago.
        Box(Modifier.padding(start = 8.dp)) {
            if (friend.playing) Bars(Tonearm.accent) else Dim(friend.ago, 12.sp)
        }
        Box {
            Box(Modifier.size(36.dp).clip(Tonearm.iconShape).clickable { menu = true }, contentAlignment = Alignment.Center) { // round: the dots menu
                Icon(Icons.dots, role = IconRole.Control, tone = IconTone.Idle, filled = true)
            }
            androidx.compose.material3.DropdownMenu(
                expanded = menu,
                onDismissRequest = { menu = false },
                containerColor = Tonearm.raised,
            ) {
                if (friend.lastfm.isNotEmpty()) {
                    androidx.compose.material3.DropdownMenuItem(
                        text = { Text("Last.fm stats", color = Tonearm.text, fontFamily = Tonearm.font) },
                        onClick = {
                            menu = false
                            stats = true
                        },
                    )
                }
                androidx.compose.material3.DropdownMenuItem(
                    text = { Text("Remove friend", color = Color(0xFFFF8095), fontFamily = Tonearm.font) },
                    onClick = {
                        menu = false
                        scope.call(onToast) { core.friendsRemove(friend.person.id); null }
                    },
                )
            }
        }
    }
}

/** A friend's Last.fm stats, from their menu: who they are, then the
 *  profile's own Last.fm section with their name. Scrolls when it's taller
 *  than the screen. */
@Composable
private fun FriendLastfmDialog(core: Core, friend: FriendLine, onDismiss: () -> Unit) {
    androidx.compose.ui.window.Dialog(
        onDismissRequest = onDismiss,
        properties = androidx.compose.ui.window.DialogProperties(usePlatformDefaultWidth = false),
    ) {
        Column(
            Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 24.dp)
                .clip(Tonearm.panelShape).background(Tonearm.raised)
                .border(1.dp, Tonearm.line, Tonearm.panelShape)
                .verticalScroll(rememberScrollState()).padding(vertical = 20.dp),
            verticalArrangement = Arrangement.spacedBy(18.dp),
        ) {
            Row(Modifier.padding(horizontal = 16.dp), verticalAlignment = Alignment.CenterVertically) {
                Face(friend.person, 48.dp)
                Column(Modifier.weight(1f).padding(start = 12.dp)) {
                    Title(friend.person.name, size = 18.sp, weight = FontWeight.Bold)
                    Dim("@${friend.person.username} • ${friend.lastfm} on Last.fm", 13.sp)
                }
            }
            LastfmSection(core, friend.lastfm, mine = false)
        }
    }
}

/** Under the Party's invite card: friends, each with Invite. */
@Composable
internal fun InviteFriends(core: Core) {
    val view = rememberFriends(core) ?: return
    if (view.friends.isEmpty()) return
    val scope = rememberCoroutineScope()
    val context = LocalContext.current
    Column {
        Dim("Invite friends", 13.sp, modifier = Modifier.padding(bottom = 4.dp))
        view.friends.forEach { friend ->
            Row(Modifier.fillMaxWidth().height(52.dp), verticalAlignment = Alignment.CenterVertically) {
                Face(friend.person, 36.dp)
                Title(friend.person.name, size = 15.sp, modifier = Modifier.weight(1f).padding(horizontal = 12.dp))
                if (friend.beside) Dim("In your Party", 12.sp)
                else SmallPill(if (friend.invited) "Invited" else "Invite", !friend.invited) {
                    if (friend.invited) return@SmallPill
                    scope.call({ android.widget.Toast.makeText(context, it, android.widget.Toast.LENGTH_SHORT).show() }) {
                        core.friendsInvite(friend.person.id)
                    }
                }
            }
        }
    }
}

/** Three still bars, as the desktop shows a friend listening now. */
@Composable
internal fun Bars(color: Color) {
    Row(Modifier.height(12.dp), horizontalArrangement = Arrangement.spacedBy(2.dp), verticalAlignment = Alignment.Bottom) {
        listOf(0.5f, 0.8f, 0.35f).forEach { h ->
            Box(Modifier.width(3.dp).fillMaxHeight(h).clip(Tonearm.barShape).background(color))
        }
    }
}

/** A short pill for a row: white while it can be pressed, faint once done. */
@Composable
private fun SmallPill(text: String, active: Boolean, onClick: () -> Unit) {
    Box(
        Modifier.height(28.dp).clip(Tonearm.iconShape)
            .background(if (active) Color(0xFFF0F0F3) else Color(0x14FFFFFF))
            .clickable(onClick = onClick).padding(horizontal = 12.dp),
        contentAlignment = Alignment.Center,
    ) {
        Text(text, color = if (active) Color(0xFF08080A) else Tonearm.text, fontFamily = Tonearm.font, fontWeight = FontWeight.Bold, fontSize = 12.sp)
    }
}

/** Someone in the search or a request list, with what their standing calls for. */
@Composable
private fun UserLine(user: FriendUser, scope: CoroutineScope, core: Core, onToast: (String) -> Unit, onAdded: () -> Unit) {
    // A request's two buttons go under the name on a narrow phone.
    WordsAndControl(Modifier.padding(vertical = 8.dp), most = 0.55f, control = {
        when (user.standing) {
            0u -> PillButton("Add", primary = true) {
                scope.call(onToast) { core.friendsAdd(user.person.username).also { scope.launch { onAdded() } } }
            }
            2u -> PillButton("Cancel") { scope.call(onToast) { core.friendsTakeBack(user.person.id).ifEmpty { null } } }
            3u -> Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                PillButton("Accept", primary = true) { scope.call(onToast) { core.friendsAdd(user.person.username) } }
                PillButton("Decline") { scope.call(onToast) { core.friendsDecline(user.person.id).ifEmpty { null } } }
            }
            1u -> Dim("Friends", 14.sp)
            else -> Dim("You", 14.sp)
        }
    }) {
        Row(Modifier.heightIn(min = 44.dp), verticalAlignment = Alignment.CenterVertically) {
            Face(user.person, 40.dp)
            Column(Modifier.padding(start = 12.dp)) {
                Title(user.person.name, size = 15.sp)
                Dim("@${user.person.username}", 13.sp)
            }
        }
    }
}

/** This account's friend link: Copy, Share, and its QR code. */
@Composable
private fun LinkCard(core: Core, username: String, link: String, onToast: (String) -> Unit) {
    val context = LocalContext.current
    val qr = remember(username) { core.friendsQr(username) }
    Row(
        Modifier.fillMaxWidth().clip(Tonearm.panelShape).background(Color(0x0DFFFFFF)).padding(16.dp),
        horizontalArrangement = Arrangement.spacedBy(16.dp),
    ) {
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(10.dp)) {
            Title("@$username", size = 16.sp, weight = FontWeight.Bold)
            Dim("Share your link, or have a friend scan the code with their phone's camera.", 13.sp, lines = 4)
            FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                PillButton("Copy link", primary = true) {
                    val clipboard = context.getSystemService(Context.CLIPBOARD_SERVICE) as android.content.ClipboardManager
                    clipboard.setPrimaryClip(android.content.ClipData.newPlainText("Tonearm friend link", link))
                    onToast("Link copied")
                }
                PillButton("Share") {
                    val send = Intent(Intent.ACTION_SEND).setType("text/plain").putExtra(Intent.EXTRA_TEXT, link)
                    context.startActivity(Intent.createChooser(send, "Share your friend link"))
                }
            }
        }
        if (qr != null) QrView(qr, Modifier.size(112.dp))
    }
}

/**
 * Friends' popups over the app, above the mini-player: a friend request, a
 * Party invite or an ask to join, each with its two buttons. An invite's
 * Join, or a host letting this phone in, opens the Party's join sheet.
 */
@Composable
fun FriendsPopups(core: Core, partyUi: PartyUi, modifier: Modifier = Modifier, onToast: (String) -> Unit) {
    val view = rememberFriends(core)
    val scope = rememberCoroutineScope()
    // A host let this phone in: ask where to listen, as a Party link does.
    LaunchedEffect(Unit) {
        while (true) {
            withContext(Dispatchers.IO) { core.friendsTakeJoin() }?.let { link ->
                partyUi.ask(core, link) { onToast(it) }
            }
            delay(1000)
        }
    }
    val popups = view?.popups.orEmpty()
    Column(modifier.padding(horizontal = 12.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        popups.takeLast(2).forEach { popup ->
            PopupCard(popup, onDismiss = { scope.launch(Dispatchers.IO) { core.friendsDismiss(popup.id) } }) { yes ->
                scope.launch {
                    val answer = withContext(Dispatchers.IO) { runCatching { core.friendsAnswer(popup.id, yes) } }
                    answer.onSuccess { a ->
                        if (a.note.isNotEmpty()) onToast(a.note)
                        a.join?.let { link -> if (core.party() == null) partyUi.ask(core, link) { onToast(it) } else onToast("Leave the Party you're in first") }
                    }.onFailure { onToast(it.message ?: "That didn't work") }
                }
            }
        }
    }
}

@Composable
private fun PopupCard(popup: FriendPopup, onDismiss: () -> Unit, onAnswer: (Boolean) -> Unit) {
    Box(
        Modifier.fillMaxWidth().clip(Tonearm.panelShape).background(Tonearm.raised)
            .border(1.dp, Tonearm.line, Tonearm.panelShape).padding(14.dp),
    ) {
        Row {
            Face(popup.person, 44.dp)
            Column(Modifier.weight(1f).padding(start = 12.dp, end = 28.dp), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                Title(popup.title, size = 15.sp, weight = FontWeight.Bold, lines = 4)
                Dim(popup.line, 13.sp)
                Spacer(Modifier.height(8.dp))
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    PillButton(popup.yes, primary = true) { onAnswer(true) }
                    PillButton(popup.no) { onAnswer(false) }
                }
            }
        }
        CloseButton(onDismiss, Modifier.align(Alignment.TopEnd).offset(x = 12.dp, y = (-12).dp), tone = IconTone.Idle)
    }
}

/** The Friends card in Settings > Connections > Tonearm: who friends see, with
 *  Edit profile, Share what I listen to, and Last.fm stats. Stealth mode,
 *  in its own Settings page, hides what you play from them. */
@Composable
internal fun FriendsProfileCard(core: Core, onToast: (String) -> Unit, onSetUp: () -> Unit) {
    val view = rememberFriends(core) ?: return
    val scope = rememberCoroutineScope()
    var editing by remember { mutableStateOf(false) }
    if (view.state == 2u) {
        Card {
            Column(Modifier.padding(20.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                Title("Friends", size = 16.sp)
                Dim("Pick a username to add friends, see what they're listening to, and join each other's Parties.", 14.sp, lines = 4)
                PillButton("Set up", primary = true, onClick = onSetUp)
            }
        }
        return
    }
    val me = view.me ?: return
    Card {
        Column(Modifier.padding(20.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
            Title("Friends", size = 16.sp)
            Dim("What your friends see of you.", 14.sp)
            WordsAndControl(most = 0.4f, control = { PillButton("Edit profile") { editing = true } }) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Face(me.person, 56.dp)
                    Column(Modifier.padding(start = 14.dp)) {
                        Title(me.person.name, size = 16.sp)
                        Dim("@${me.person.username}", 14.sp)
                    }
                }
            }
            SwitchSetting("Share what I listen to", me.sharing, subtitle = "Friends see what you play, and the Party you host, while Tonearm Connect is on.") { on ->
                scope.call(onToast) { core.friendsSetSharing(on); null }
            }
            val lastfm = remember(Prefs.version) { core.connections().lastfmUser }
            if (lastfm.isNotEmpty()) {
                SwitchSetting("Show my Last.fm stats", me.showLastfm, subtitle = "Friends see your scrobbles and top artists, songs and albums from $lastfm.") { on ->
                    scope.call(onToast) { core.friendsSetLastfmShow(on); null }
                }
            }
        }
    }
    if (editing) EditProfileDialog(core, me.person, me.usernameNote, onToast) { editing = false }
}

/** Edit profile: the picture (changed at once), then the name and username, saved together. */
@Composable
private fun EditProfileDialog(core: Core, person: FriendPerson, note: String, onToast: (String) -> Unit, onDismiss: () -> Unit) {
    val scope = rememberCoroutineScope()
    val account = rememberAccount(core)
    val photo = (account as? AccountState.SignedIn)?.account?.photo.orEmpty()
    var name by remember { mutableStateOf(person.name) }
    var username by remember { mutableStateOf(person.username) }
    var error by remember { mutableStateOf("") }
    var busy by remember { mutableStateOf(false) }
    androidx.compose.ui.window.Dialog(onDismissRequest = onDismiss) {
        Column(
            Modifier.fillMaxWidth().clip(Tonearm.panelShape).background(Tonearm.raised)
                .border(1.dp, Tonearm.line, Tonearm.panelShape).verticalScroll(rememberScrollState()).padding(20.dp),
            verticalArrangement = Arrangement.spacedBy(14.dp),
        ) {
            Title("Edit profile", size = 18.sp, weight = FontWeight.Bold)
            Row(verticalAlignment = Alignment.CenterVertically) {
                Face(person, 64.dp)
                Column(Modifier.padding(start = 14.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    if (photo.isNotEmpty()) {
                        PillButton("Use YouTube Music picture") {
                            scope.call(onToast) {
                                val bytes = pictureFrom(photo) ?: error("Couldn't get your YouTube Music picture")
                                core.friendsSetPicture(bytes); null
                            }
                        }
                    }
                    if (person.picture.isNotEmpty()) {
                        PillButton("Remove picture", danger = true) { scope.call(onToast) { core.friendsSetPicture(null); null } }
                    }
                }
            }
            Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                Dim("Name", 13.sp)
                Field(name, { name = it }, "Name")
            }
            Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                Dim("Username", 13.sp)
                Field(username, { username = it }, "Username")
                // Why saving failed takes the note's line, so nothing moves.
                Text(
                    error.ifEmpty { note },
                    color = if (error.isNotEmpty()) Color(0xFFFF8095) else Tonearm.dim,
                    fontFamily = Tonearm.font, fontSize = 13.sp, minLines = 2, maxLines = 4,
                )
            }
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.End)) {
                PillButton("Cancel", onClick = onDismiss)
                PillButton(if (busy) "Saving…" else "Save", primary = true) {
                    if (busy) return@PillButton
                    busy = true
                    scope.launch {
                        val result = withContext(Dispatchers.IO) { runCatching { core.friendsSaveProfile(name, username) } }
                        busy = false
                        result.onSuccess { onDismiss() }.onFailure { error = it.message ?: "Couldn't save" }
                    }
                }
            }
        }
    }
}

/**
 * Friends' popups as notifications while the app isn't on screen, with the
 * same two buttons. Runs as long as the app's process does (the playback
 * service keeps it while music plays).
 */
object FriendsAlerts {
    private const val CHANNEL = "friends"
    @Volatile private var started = false

    fun start(context: Context, core: Core) {
        if (started) return
        started = true
        val app = context.applicationContext
        if (Build.VERSION.SDK_INT >= 26) {
            val channel = NotificationChannel(CHANNEL, "Friends", NotificationManager.IMPORTANCE_HIGH)
            channel.description = "Friend requests, Party invites and asks to join"
            app.getSystemService(NotificationManager::class.java).createNotificationChannel(channel)
        }
        CoroutineScope(SupervisorJob() + Dispatchers.IO).launch {
            // Notifications up, by popup id: one whose popup has gone
            // (answered on another device, or taken back) comes down.
            val posted = mutableSetOf<String>()
            while (true) {
                val alerts = runCatching { core.friendsTakeAlerts() }.getOrDefault(emptyList())
                if (!AppVisible.on) alerts.forEach { post(app, it); posted += it.id }
                if (posted.isNotEmpty()) {
                    val waiting = runCatching { core.friendsPopupIds() }.getOrNull()?.toSet()
                    if (waiting != null) {
                        posted.filter { it !in waiting }.forEach {
                            runCatching { NotificationManagerCompat.from(app).cancel(it.hashCode()) }
                            posted -= it
                        }
                    }
                }
                delay(2000)
            }
        }
    }

    private fun post(context: Context, popup: FriendPopup) {
        val id = popup.id.hashCode()
        fun action(yes: Boolean): PendingIntent = PendingIntent.getBroadcast(
            context,
            id * 2 + if (yes) 1 else 0,
            Intent(context, FriendsActionReceiver::class.java)
                .putExtra("id", popup.id).putExtra("yes", yes).putExtra("notification", id),
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )
        fun screen(uri: String, code: Int): PendingIntent = PendingIntent.getActivity(
            context, code, Intent(context, MainActivity::class.java).setData(android.net.Uri.parse(uri)),
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )
        // An invite's Join needs the app (the sheet that asks where to
        // listen), and Android won't open it from a broadcast: it opens it.
        val joins = popup.id.startsWith("r:").not() && popup.yes == "Join"
        val yes = if (joins) screen("tonearm://friends/answer?id=${android.net.Uri.encode(popup.id)}&yes=1", id * 2 + 1) else action(true)
        val notification = NotificationCompat.Builder(context, CHANNEL)
            .setSmallIcon(R.drawable.logo_tonearm)
            .setContentTitle(popup.title)
            .setContentText(popup.line)
            .setAutoCancel(true)
            .setContentIntent(screen("tonearm://friends", id))
            .addAction(0, popup.yes, yes)
            .addAction(0, popup.no, action(false))
            .build()
        runCatching { NotificationManagerCompat.from(context).notify(id, notification) }
    }
}

/** A notification's Accept, Decline, Let in or Not now: answered without opening the app. */
class FriendsActionReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        val id = intent.getStringExtra("id") ?: return
        val yes = intent.getBooleanExtra("yes", false)
        NotificationManagerCompat.from(context).cancel(intent.getIntExtra("notification", 0))
        val core = context.tonearmCore
        val pending = goAsync()
        Thread {
            try {
                runCatching { core.friendsAnswer(id, yes) }
            } finally {
                pending.finish()
            }
        }.start()
    }
}
