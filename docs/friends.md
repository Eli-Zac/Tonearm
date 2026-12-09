# Friends

Plan for seeing what your friends are listening to, as Spotify's Friend
Activity does, and for bringing friends into a Party: invite a friend to
yours, or ask to join theirs, with the other side getting a popup to accept.

The feature is called **Friends** in the apps, the docs, the code and commit
messages; the list of what they play is **Friend activity**.

## What it should do

- **A profile.** Each Tonearm account has a unique **@username**, a display
  name and a picture. The name and picture start from the YouTube Music
  profile and can be changed in Tonearm. They are what friends see.
- **Add friends.** Search by username, or share your friend link
  (`https://tonearm.eli-zac.dev/u/<username>`) or its QR code, which opens
  Tonearm on the person's profile with Add friend. A friend request has to be
  accepted; either side can remove the friendship later.
- **Friend activity.** A list of friends with what each is playing (song,
  artist, art) or, when they've stopped, the last song and how long ago.
  Tapping a song plays it; tapping the friend opens their profile. A friend
  who is hosting a Party shows it, with Ask to join.
- **Sharing.** On by default. Settings has Share what I listen to (off hides
  you from everyone's Friend activity) and Private session, which hides you
  until you turn it off or for the rest of the day, as Spotify has it.
- **Invite to your Party.** The Party's Invite card gets a Friends section:
  tap a friend to send an invite. They get a popup "Eli invited you to a
  Party" with Join and Not now.
- **Ask to join.** On a friend hosting a Party, Ask to join sends the host a
  popup "Sam wants to join your Party" with Let in and Decline. Let in joins
  the asker straight away; Decline tells them no.
- **Popups.** A card in the app with the buttons when Tonearm is open, and a
  system notification with the same buttons (a Windows toast, an Android
  notification) when it is running but not in front.

## What exists already

- **Account server** (`server/`): accounts are an email address only
  (`accounts` in `0001_init.sql`), with devices, settings and Discord linking.
- **Tonearm Connect hub** (`server/src/connect.ts`): one `ConnectHub`
  Durable Object per account, with every signed-in device of that account
  connected by WebSocket while the app runs. It already gets each device's
  playback state. This is how activity, requests and popups reach a device:
  one account's hub can tell another account's hub, which passes it to that
  account's devices.
- **Party** (`server/src/party.ts`, core `party.rs`): links, codes, joining
  with a name, the host's controls. `party::hosting_link()` knows the hosted
  Party's link (used by Discord's Listen along button).
- **QR codes**: core `account::pair_qr`, drawn on both apps' Pair a device
  pages; the phone scans with Google's code scanner.
- **Landing page** (`site/`): already opens the app from `/party/<code>`
  through `tonearm://` and App Links; `/u/<username>` works the same way.
- **No system notifications yet** on either app (besides the phone's media
  notification), so the toast and the Android notification are new.

## How it works

### The server

New D1 tables (`0006_friends.sql`):

- `profiles`: account id, `username` (unique, lowercase), `display_name`,
  `picture` (a small WebP, at most 64 KB, as a blob; served from
  `/v1/pictures/<account>?v=<hash>`, cached), `sharing` (on/off),
  `private_until` (ms or null).
- `friends`: pairs of accounts, with `status` (`pending` from one side, or
  `accepted`), and when.
- `activity`: each account's latest song: video id, title, artist, art,
  playing or not, when it started or stopped, and the hosted Party's code if
  any. One row per account, overwritten.

Routes (signed in):

- `GET/PUT /v1/profile`: your own username, name, picture, sharing.
  `GET /v1/users/<username>`: someone's public profile (name, picture,
  whether you're friends).
- `GET /v1/friends`: friends, incoming and outgoing requests, each friend's
  latest activity (left out when they don't share or are in a private
  session).
- `POST /v1/friends` (by username) to send a request or accept one;
  `DELETE /v1/friends/<account>` to decline, cancel or remove.
- `POST /v1/friends/<account>/invite`: invite a friend to the Party you host.
- `POST /v1/friends/<account>/ask`: ask to join the Party a friend hosts.
  `POST /v1/asks/<id>` with `let_in` or `decline`: the host's answer.

Live updates go through the hubs. When a device's state reaches its
`ConnectHub` and the song or play/pause changed, the hub writes `activity`
and, at most once every few seconds, tells each friend's hub, which passes a
`friend` message to that account's devices. Invites, asks, answers and new
friend requests go the same way as messages of their own. Only friends can
send any of these, and only accepted friends see activity.

An accepted ask sends the asker a `let_in` message with the Party link; the
asker's app joins it as if the link had been opened. An invite carries the
link too. A Party's join stays open to anyone with the link, as it is now:
asking is how a friend gets the link, not a new lock on the Party.

### Usernames

3 to 20 characters: letters, digits, `_` and `.`, kept lowercase, not
starting or ending with `.`. Some are reserved (`admin`, `tonearm`, `party`,
`support` and the like). An account with no username can still use
everything else in Tonearm; Friends asks for one the first time it opens. A
username can be changed (not more than once a week), and the old one is free
again after that.

### The apps

- **Core** (`friends.rs`): profile, friends, requests, activity, invite,
  ask and answer, and the hub messages, with tests. Each device sends what it
  plays already (Connect states), so nothing extra is sent for activity.
- **Desktop**: a Friend activity panel on the right, which can be shown or
  hidden as the Queue panel is; Add friend (search, your link and QR); the
  profile page in Settings; the Friends section in the Party's Invite card;
  popup cards in the app; Windows toasts with buttons when the window isn't
  in front.
- **Phone**: Friend activity as a screen from Home's header; the same
  profile, add, invite and ask; in-app cards; Android notifications with
  action buttons (asks for notification permission on Android 13+ the first
  time it's needed).

### When Tonearm isn't running

Popups and live activity reach a device over its hub connection, so they
arrive while the app runs (in front or behind, and on the phone while it
plays or stays connected). With the app closed, nothing pops up; the friend
request or invite is still there next time it opens. Waking a closed phone
app would need Firebase Cloud Messaging, which Tonearm doesn't use; it can be
added later if wanted.

## Security and limits

- Usernames are public on purpose. Email addresses are never shown to
  anyone.
- Activity, invites and asks only go between accepted friends. A request can
  be sent to anyone with a username, limited per account per day, and a
  declined request can't be repeated for a week.
- Pictures are re-encoded by the app to a small WebP before upload; the
  server refuses anything over 64 KB or not WebP.
- Friends see songs only, never devices, history or which account services
  you use.
- Removing a friend stops activity and messages both ways at once.

## Phases

Each phase works on its own and is tested before the next starts.

1. **Server and core.** The tables, the routes, usernames, pictures, the
   hub-to-hub messages, `/u/<username>` on the landing page. Core
   `friends.rs` with tests, tried with the command-line example and two
   accounts.
2. **Desktop.** Profile, Add friend, Friend activity panel, invites and asks
   with in-app cards and Windows toasts. Tried with two desktop copies under
   two accounts.
3. **Phone.** The same on Android, with notifications. Tried phone and
   desktop together.

Rough size: phase 1 about one session, phases 2 and 3 about one each, plus
testing on real devices with two accounts.

**Status:** phase 1 is built: `server/src/friends.ts` (with the hub's
activity in `connect.ts` and Party start and end feeding `hosting`),
`0006_friends.sql`, `site/public/user.html`, core `friends.rs` (updates
arrive as `connect::Event::Friends` and `connect_link::Todo::Friends`, which
the apps ignore until phases 2 and 3), and `examples/friends.rs`. Tried
against `wrangler dev` with two accounts: usernames and their limits,
search, requests, accepting, declining and the week's block, renaming,
pictures, live activity (playing, stopped), private session, a Party showing
and going, invites, asks, Let in, and removing a friend.

Phase 2 (desktop) is built: `src/friends.rs` and `src/notify.rs`, with the
core's `friends::Book` (shared with the phone) keeping the list and which
requests and asks were already shown. Friend activity is side panel 6,
opened from the people button beside Settings (a red dot while a request
waits), laid out after Spotify's Listening activity: a Start a Party card,
then each friend's name, time, "Song • Artist", and a line for a Party (Ask
to join, or Invite while this computer hosts). Add friend searches
usernames or a pasted link and shows this account's link and QR. The
profile (name, username, YouTube Music picture, sharing, private session
until midnight) is in Settings > Connections > Tonearm, and the Party's Invite
card lists friends to invite. Popups sit above the player's right end; a
Windows notification carries the same buttons as `tonearm://friends/yes|no/<id>`
links while the window isn't in front. Without Tonearm Connect's link
(off, or connecting) the list is fetched every 30 s instead, so popups still
come, later; and only with it on does this computer's own listening reach
friends. Tried with a test copy and two command-line accounts against
`wrangler dev`: setup, a live request and its popup, Accept, live songs,
Ask to join and Let in both ways, Invite, Start a Party from the card,
search, the link card and Settings.

Phase 3 (phone) is built: `crates/tonearm-android/src/friends.rs` (the view,
calls and popups over the core's `Book`, with a half-minute fetch while
Tonearm Connect isn't live) and `FriendsScreen.kt`: Friend activity from
Home's people button (a red dot while a request waits), the same rows and
Start a Party card as the computer, Add friend with search and the link
(Copy, Share, QR), popups above the mini-player, the Friends card and Edit
profile in Settings > Connections > Tonearm, and friends to invite under the
Party's invite card. While the app is away, popups become notifications
(channel "Friends", asked for on Android 13+ once Friends is set up) with
the two buttons: an invite's Join opens the app on the Party's join sheet,
the others are answered by a broadcast receiver. Friend links
(`/u/<name>`, `tonearm://friend/<name>`) open Add friend on them. Tried on
the emulator against `wrangler dev` (pointed there by a
`test-account-server.txt` in the app's files, which only adb can put on a
debuggable build), with a command-line account as the friend.

## Decided

- Friends are added by @username or a friend link/QR, and requests have to
  be accepted.
- The name and picture friends see are set in Tonearm, starting from the
  YouTube Music profile.
- Sharing what you listen to is on by default, with a switch and Private
  session.
- Invites and asks pop up as an in-app card, and as a system notification
  when Tonearm is running but not in front.
