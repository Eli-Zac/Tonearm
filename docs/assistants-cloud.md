# AI assistants through the cloud

A plan to move Tonearm's MCP server, today a copy of Tonearm on the laptop
(`src/assistants.rs`), to the account server at `api.tonearm.eli-zac.dev`,
with the same tools behaving the same way. The local server stays until
the parity checklist at the end passes.

**Status (2026-12-12):** deployed, and signed in to from Claude. The Worker
(`server/src/assistants.ts`, migration 0017), the hub's `/assistant` route
and phone fallback, the Windows and Android sides and the account switch
are in; a local test against `wrangler dev` (fake devices and assistant)
passes. The hub answers two tools itself: `list_devices` and `play_on`
(moves playback as the Devices panel does). It asks each computer online for
the Cast devices it sees (`cast_devices`) and has it cast (`cast_to`); a
computer's own server answers the two without the hub. Both apps list
the connected assistants in Settings with a Disconnect button. Open to
everyone since 0.26.2 (`ASSISTANTS_OPEN`).

Decisions (2026-12-12):
- **No player card** in the cloud version for now (section 2, "Cards").
- **The local server stays in this update**, for use without an account.
  It is removed in a later update, once the cloud version has run well for
  a while (section 4, step 7).
- **Phone fallback.** When no Windows device is online, the basic controls
  go to Tonearm on the phone (section 2, "Phone fallback").
- **One AI assistants switch for the whole account**, not one per device.
  Windows and the phone both follow it, so the phone fallback needs nothing
  turned on per device (section 2, "The account switch").

## 1. What the local server does today

### How it runs
- Claude starts `<data>/assistants/tonearm-mcp.exe --mcp`, a copy of
  tonearm.exe, so a running assistant never blocks an update
  (`refresh_copy`). It speaks MCP as JSON-RPC lines over stdin/stdout.
- The copy answers protocol messages itself and hands every tool call to the
  open Tonearm over a localhost TCP connection (`Link`), with a random
  256-bit key kept with the other secrets (`mcp-link`). A caller without the
  key gets no answer. Calls are at most 1 MiB, and the copy waits up to 120 s
  for an answer.
- The setting (`mcp-on`, Settings > Connections > AI assistants, off by
  default) is checked on every call.
- Setup buttons: add to Claude Desktop (writes `claude_desktop_config.json`,
  keeping its other settings), copy the `claude mcp add` command, copy the
  JSON for other apps.

### Protocol
- `initialize`: MCP versions 2025-11-25, 2025-06-18, 2025-03-26 and
  2024-11-05 (an unknown version gets the newest). Capabilities are tools
  and resources, with the instructions text.
- `ping`, `tools/list`, `resources/list`, `resources/templates/list` (empty),
  and `resources/read` for `ui://tonearm/card.html`, the card page
  (`src/assistant_card.html`, `text/html;profile=mcp-app`, with the cover
  hosts as its CSP and no border).
- Errors: -32700 for input that isn't JSON, -32601 for an unknown method,
  -32602 for an unknown tool, -32002 for an unknown resource. A tool that
  fails answers `isError: true` with a sentence saying why.
- Answers with a card carry it in `_meta["tonearm/card"]`.

### The 29 tools
| Tool | What it does | Card |
|---|---|---|
| now_playing | Song, place, what's next, volume, shuffle, repeat, sleep timer, vocals, liked, bpm and key | player |
| song_info | bpm, key, Camelot key, sections, where it's sung, credits; analyses it first if needed (waits up to 40 s) | song |
| get_queue | The song playing and up to 50 after it | queue |
| search | YouTube Music search, 25 results, by type | none |
| show_songs | Shows 1 to 50 items as a card | list |
| list_songs | Songs of an album, playlist, artist or Tonearm mix (up to 500) | none |
| list_playlists | The library's playlists, Liked Music first (needs YouTube Music sign-in) | none |
| listening_history | 50 recent songs, 20 top artists | none |
| play | Replaces the queue; shuffle and mix options; a playlist with mix mode always mixes | player |
| add_to_queue | Up to 50, optionally next and mixing in | none |
| remove_from_queue | Up to 50, only songs after the one playing | none |
| control | play, pause, next, previous | none |
| seek | Moves within the song playing | none |
| set_volume | Refused when the playing device keeps its own volume | none |
| control_window | Full screen, expanded Now playing, the mini player, the side menu and the side panels; one tool, so one permission | none |
| play_order | Shuffle (off, on, smart) and repeat (off, all, one) | none |
| sleep_timer | After some minutes, or at the end of the song or queue; refused while another device plays | none |
| set_vocals | The Vocals slider; says why when a song's can't be turned down | none |
| list_devices | The account's devices and the computer's Cast devices | none |
| play_on | Moves playback to one of them | none |
| like_song | Through the heart button for the song playing, otherwise via YouTube Music and Last.fm | none |
| create_playlist | Private playlist with songs; shows a toast | list |
| add_to_playlist | Skips songs already in it; Liked Music refused | none |
| set_mix_mode | Playlists only; DJ mixes always mix | none |
| order_to_mix | Orders up to 100 by tempo, key and energy; songs not analysed yet come back apart and start analysing | none |
| get_transition | Both songs' sound and the transition as it would play | none |
| set_transition | Saves a transition marked as the assistant's; one made by hand needs `replace` | mix |
| preview_transition | Plays the transition from just before it | none |
| card_player | Only for the card's buttons (visible to the app, not the model): toggle, next, previous, seek, jump, and refilling a card from `shown` | player |

Behaviour that has to stay:
- The `seen` cache: items listed to the assistant keep their title and cover,
  so playing them doesn't ask YouTube again.
- Toasts and page reloads on the laptop after playlist changes.
- The same refusal sentences: turned off, Tonearm not open, Tonearm busy,
  not signed in to YouTube Music, a music video can't be mixed, and so on.
- No tool deletes songs or playlists.
- **Card follow-along.** A visible player card calls `card_player` about
  every 3 seconds (`assistant_card.html` lines 344 to 355). The cloud
  version leaves the player card out (decided 2026-12-12, see "Cards"
  below).

## 2. Design

### Reaching the laptop behind NAT: the Tonearm Connect socket
Every signed-in device already keeps one outbound WebSocket to its account's
`ConnectHub` Durable Object (`server/src/connect.ts`). Pings on it are
answered without waking the hub. That socket is the way in: nothing new is
opened on the laptop, and nothing has to get through NAT.

```
Claude ──HTTPS POST /mcp──▶ Worker ──fetch /assistant──▶ ConnectHub (account)
                                                          │ assistant_call
                                                          ▼
                              laptop's existing Connect socket ─▶ Tools::run
                                                          ▲ assistant_reply
Claude ◀──── JSON-RPC result ◀─── Worker ◀────────────────┘
```

1. **Worker `/mcp`** (Streamable HTTP, plain JSON answers, no SSE, no
   session id). It checks the token, then answers `initialize`, `ping`, the
   lists and `resources/read` itself, so those never touch the hub. The card
   page is the same `src/assistant_card.html`, bundled as text. The tool list
   is a JSON file generated from Rust's `tools()`, and a Rust test fails if
   the two drift apart, so there is one source of truth.
2. **`tools/call`** goes to the account's hub as
   `POST /assistant {tool, arguments}`. No new Durable Object class is
   needed.
3. **The hub picks a device:**
   - The account switch is checked first, by the Worker (see "The account
     switch"); when it's off, nothing reaches the hub.
   - Only devices whose hello says they can run assistant calls:
     `assistant: "full"` (the Windows build) or `"basic"` (the Android
     build). Older versions send neither and are never picked.
   - Windows devices first: the one playing, then the one heard from last.

   It sends `{type: "assistant_call", id, tool, arguments}` and keeps a
   promise for the `id` in memory. The open request keeps the hub awake, so
   the promise survives.
   - The matching `assistant_reply {id, ok | error, card}` resolves it.
   - Unanswered after 120 s: "Tonearm didn't answer."
   - The socket closes first: the same error at once.
   - No Windows device online, but a phone is: the basic controls go to the
     phone (see "Phone fallback").
   - No device online at all: "Tonearm isn't open. Ask the user to open it,
     then try again."
   - Switch off: "AI assistants are turned off in Tonearm. The user can turn
     them on in Settings, Connections, AI assistants." This is today's
     sentence, sent by the Worker.
4. **Desktop.** One function, `run_call(tool, arguments) -> Reply`, holds
   the `Tools::run` + `card` code now inside `Link::open`. Both the local
   link and the socket handler call it, so the two paths can't drift.
   `Tools` (and its `seen` cache) lives once in the app and is shared by
   both paths.
5. **Limits.** The hub cuts messages at 64 KiB. Allow `assistant_reply` up
   to 1 MiB, to match `LONGEST`: a 500-song `list_songs` answer is about
   200 KB. The existing 50 messages per 10 s limit is fine.

### Cards
Decided 2026-12-12: the cloud version has **no player card** for now, as
it is the only card that polls. The other cards stay, as none of them polls:

| Card | Shown by | Calls it makes |
|---|---|---|
| song | song_info | one `card_player` refill as it shows |
| queue | get_queue | one refill; one `card_player` jump per row clicked |
| list | show_songs, create_playlist | one refill; one `play` per row clicked |
| mix | set_transition | one refill |

How:
- The cloud `tools/list` leaves `_meta.ui` off `now_playing` and `play`, so
  Claude shows no card for them. Their text answers stay the same. This is
  the one intended difference from the local list, and the drift test
  checks for exactly that.
- `card_player` stays in the list, since the other cards use it to fill
  themselves and for queue jumps.
- The Worker drops any card of kind `player` from an answer, so a
  `card_player` answer can never draw one.
- The card page file stays the same. Its player code just never runs in
  the cloud.
- Bringing the player back later needs an update that doesn't poll, such as
  refreshing only at the song's end.

### The account switch
Decided 2026-12-12: one AI assistants switch for the whole account.
- **Where it lives.** A key, `assistants`, in the account settings the apps
  already sync (D1 `settings`, `/v1/settings`). It's `1` or `0`, off when
  missing. No new table or route is needed.
- **Where it's shown.** Settings > Connections > AI assistants on both the
  Windows build and the Android build is the same switch, marked "For all
  your devices". Turning it on or off on one device changes it everywhere
  at the next settings sync.
- **Who enforces it.** The Worker, on every cloud call, so a device that
  hasn't synced yet can't be used while it's off. The token lookup reads
  the switch in the same query (a join on the `settings` primary key), so
  it costs one more row read per call and no extra request.
- **Effect.** Turning it off stops cloud calls at once, even with
  connected assistants still listed. Their tokens stay, so turning it back
  on needs no new sign-in. Disconnect is what removes a token.
- **Devices don't check it.** The phone and Windows answer any assistant
  call the hub sends, as only the Worker can let one through. The phone
  fallback works as soon as the switch is on.
- **Signed out.** The local server still needs a switch with no account,
  so a signed-out Windows device keeps `mcp-on` as its own setting.
  - Signed in, the local server follows the account switch, which the app
    copies into `mcp-on` on every sync, so the local copy reads it as
    today.
  - Signing out keeps whatever the switch was last.
- **Moving from today's per-device switch.** The first time a signed-in
  device with `mcp-on` = 1 syncs, if the account has no `assistants` key
  yet, it writes `assistants` = 1. This way the local server doesn't go
  silent for anyone using it now. If any one device had it on, the account
  starts on.

### Phone fallback
Decided 2026-12-12: when no Windows device is online, the basic controls go
to Tonearm on the phone. With the account switch on, nothing needs turning
on per device. The hub sends them as the
Tonearm Connect commands the phone already obeys from other devices
(`connect_link.rs`, `Command::parse`), so no new path to the phone is
needed.

| Tool | On the phone | Answer |
|---|---|---|
| control play, pause | `play` / `pause` | "Done.", or "Already playing." / "Already paused." from the phone's kept state |
| control next, previous | `next` / `previous` | "Done." |
| set_volume | none: the phone keeps its volume to itself, so its state has none | "The device playing keeps its volume to itself.", the same sentence the laptop gives when controlling the phone |
| add_to_queue (next too) | one `add {item: {video_id}, next}` per song, at most 50 | "Added N to the queue." |
| any other tool | none | "This needs Tonearm open on a Windows computer. With only <phone> online, Tonearm can play, pause, skip, change the volume and queue songs." |

How it works:
- **Which phone.** Devices whose hello says `assistant: "basic"`: first the
  one playing, then the one heard from last.
- **No switch per phone.** The account switch covers it (see above).
- **Confirming.** Commands to a device don't answer back, so the hub waits
  up to 3 s for the phone's next `state` message. If it arrives, the answer
  uses it; if not, "Sent to <phone>."
- **"Nothing is in the queue."** Sent from the kept state when the phone has
  no song, as on Windows.
- **Commands from the assistant** carry `from: "assistant"` and the
  client's name (such as "Claude") as `from_name`. Today `from` is always a
  device.
- **Queued songs need their details.** The phone's `add` takes the item as
  sent, and with no laptop to look the song up the cloud has only its id,
  so the row would have no title or cover. Change in the Android core: an
  `add` whose item has no title is looked up first, as `Tools::song` does on
  Windows, then queued. This also helps any other device that sends a bare
  id.
- **mix on add_to_queue.** Turning mix mode on needs the laptop's queue
  logic, so on the phone it is answered with "Mixing in needs Tonearm on a
  Windows computer." and nothing is queued.
- **No other tools.** Search, lists, playlists, likes and transitions all
  need YouTube Music and Tonearm's analysis on a Windows device, so they
  aren't part of the fallback.

### Auth
Remote MCP clients sign in with OAuth 2.1. Claude's custom connectors
expect this.
- **Metadata.** The Worker serves
  `/.well-known/oauth-protected-resource` and
  `/.well-known/oauth-authorization-server`, and `/mcp` answers 401 with
  `WWW-Authenticate` pointing at them.
- **Endpoints.** `/oauth/register` (dynamic client registration, plus
  client ID metadata documents), `/oauth/authorize` (PKCE S256 required)
  and `/oauth/token`.
- **Signing in** uses the email code the apps already use (`/v1/auth/code`,
  `/v1/auth/verify` logic). The consent page then names the client
  ("Claude wants to control Tonearm on your devices") with Allow and Deny.
- **Tokens** are 256 random bits, stored as SHA-256 in D1 (migration
  `0017_assistant_tokens`):
  - `assistant_tokens(token_hash PK, account_id, client_id, client_name,
    kind, created, last_used, expires)`;
  - access tokens last 24 h, refresh tokens 90 days, rotated on use;
  - one primary-key read per call; `last_used` is written at most hourly.
- **Revoking.** The account page and Settings > Connections > AI assistants
  list connected assistants with Disconnect. Removing an account or signing
  out everywhere revokes them too.
- **The account switch** decides whether any call goes through (see "The
  account switch").
- **Limits.** A new `ASSISTANT` rate-limit binding allows 120 calls a minute
  per account.

## 3. Request volume and Cloudflare limits

Free plan, reset 00:00 UTC (from Cloudflare's pricing pages):
- Workers: 100,000 requests a day, 10 ms of CPU per request.
- Durable Objects: 100,000 requests a day and 13,000 GB-s of duration a
  day. Incoming WebSocket messages are billed 20 to 1, outgoing ones are
  free, and duration is billed only while an object is awake.
- D1: 5,000,000 rows read and 100,000 rows written a day.
- Past any of these, requests fail until the reset.

Cost of each piece:
| Event | Worker requests | DO requests | D1 reads |
|---|---|---|---|
| Chat start (initialize, initialized, tools/list, card page) | ~4 | 0 | ~4 |
| One tool call | 1 | 1.05 (fetch plus the reply message) | 2 (token and the account switch) |
| A card showing (its one `card_player` refill) | 1 | 1.05 | 2 |
| A row clicked on a card | 1 | 1.05 | 2 |
| A phone fallback call (command, then the phone's state message) | 1 | 1.05 | 2 |

A phone fallback call holds the hub awake for at most 3 s while it waits
for the phone's state: at most 0.4 GB-s, the same as a quick laptop call.
add_to_queue sends one command per song, but outgoing messages are free.

A heavy day for one person (20 chats, 150 tool calls, 20 cards shown, 30
row clicks):
- about 280 Worker requests, 210 DO requests and 500 D1 reads (the switch
  adds one row per call);
- DO time awake is about 150 calls × 3 s × 0.125 GB ≈ 56 GB-s, and at
  most about 750 GB-s if every call waited 40 s for analysis.

That's under 0.3% of each daily limit. CPU per request is JSON and one
SHA-256, well under 10 ms. Every request comes from a person or the
assistant doing something. Nothing runs on a timer, so a chat left open
costs nothing.

**The polling removed: the player card's follow-along.** Locally, every
visible player card calls `card_player` every ~3 s:
- 1,200 calls an hour for each card, about 2,460 Worker plus DO requests
  in the cloud;
- each of those is also a round trip to the laptop;
- a few cards left on screen for an evening would use a noticeable share
  of the daily limit, and a few dozen users doing it would use all of it.

The cloud version drops that card (see "Cards" in section 2), so this cost
is zero.

Other things to avoid:
- Waiting in the cloud. `song_info`, `get_transition` and the other
  analysis waits keep sleeping on the laptop, where waiting is free. The
  hub only holds one promise per call and never loops.
- A second sweep alarm. The hub's 30 s sweep while devices are connected is
  existing cost, and assistant calls reuse it.
- The laptop asking the cloud for work. Calls arrive on the open socket.
- Asking the phone how it's doing. Fallback answers come from the state the
  phone already sends on every change.
- `last_used` writes on every call. They're throttled to once an hour.

**Headroom.** One active assistant user is about 1,000 requests on a heavy
day. Before building, check today's daily Worker and DO request counts in
the Cloudflare dashboard. If the existing app already uses more than half
the free requests, plan for Workers Paid ($5 a month, 10 million requests a
month).

## 4. Migration

1. **Pre-checks.**
   - Read today's request counts.
   - Confirm MCP Apps cards show for a remote connector in Claude on the web,
     on desktop and on the phone, using a stub `/mcp` on a test route.
2. **Desktop refactor, no behaviour change.**
   - Pull the code into `run_call`.
   - Add the tools-JSON export and its drift test.
   - All existing `assistants.rs` tests pass, plus a test that both paths
     give the same reply.
3. **Server, for developers only.**
   - OAuth, migration 0017, `/mcp` and the hub's `/assistant` route plus the
     new message types.
   - Allowed only for accounts in the `developers` table until step 6.
   - Deploying and the migration each need the user's yes.
4. **Apps.**
   - Both apps show the account switch in Settings > Connections > AI
     assistants, synced as `assistants`. A signed-in device with `mcp-on`
     = 1 starts the account on, and the switch is copied into `mcp-on` for
     the local server.
   - The Windows build handles `assistant_call` and sends
     `assistant: "full"` in its hello.
   - The Android build sends `assistant: "basic"`, obeys commands from the
     assistant, and looks up an added song that has no title.
   - Both ship in the same release, still with the local server, which
     stays in this update for use without an account.
5. **Parity run** with both connectors in Claude Code at once:
   - `claude mcp add tonearm-local …`
   - `claude mcp add --transport http tonearm-cloud https://api.tonearm.eli-zac.dev/mcp`
   - Then the checklist below, same input to both, answers compared.
6. **Open to everyone.** The Settings page shows the connector address and
   a "how to add it" line. The local server stays as "Use without an
   account".
7. **Retire the local server in a later update,** not this one. That
   happens once the cloud version has run well for a while: releases with
   no parity bugs and no surprises in Cloudflare's counts, and the user
   says yes. Remove the copy exe, `Link`, the Claude Desktop config writer
   and the `--mcp` switch, and drop `mcp-on`, leaving the account switch
   alone. Using
   it without an account ends then, so that release's notes say so.

### Parity checklist
Protocol:
- [ ] `initialize` with each of the 4 versions and an unknown one gives the same version, capabilities and instructions.
- [ ] `tools/list` matches the local one byte for byte, except that `now_playing` and `play` have no `_meta.ui`. Annotations, the other tools' card `_meta`, and `card_player`'s app-only visibility are the same.
- [ ] `resources/list` and `resources/read` give the same page, CSP and border setting; an unknown URI gives -32002.
- [ ] Not-JSON gives -32700, an unknown method -32601, an unknown tool -32602; notifications get no answer.
- [ ] No token or a bad token gives 401 with the metadata link; a revoked token stops working at once.

Each tool, run through both connectors with the same arguments; the text answer matches, and so does the card, except that now_playing and play show none in the cloud:
- [ ] now_playing: playing, paused, nothing in the queue. No card in Claude.
- [ ] song_info: analysed song; song never analysed (answers within 40 s, or gives the "try again" sentence).
- [ ] get_queue: more than 50 ahead shows `more_after_these`.
- [ ] search: each type.
- [ ] show_songs: 1 id, 50 ids, 51 ids (refused), an id never seen.
- [ ] list_songs: album, playlist of 500 or more (the reply goes over 64 KiB), artist, DJ mix.
- [ ] list_playlists and listening_history, signed in and signed out of YouTube Music.
- [ ] play: one song, several, a playlist with mix mode on, with shuffle, with mix. No card in Claude.
- [ ] add_to_queue (next, mix) and remove_from_queue (some found, none found).
- [ ] control (all four, plus already playing or paused), seek, set_volume (and refused on a remote device).
- [ ] like_song: the song playing, another song, taking the like back.
- [ ] create_playlist and add_to_playlist: the toast shows on the laptop, a duplicate is skipped, Liked Music is refused (use a throwaway playlist).
- [ ] set_mix_mode on, off, on a DJ mix (refused).
- [ ] order_to_mix: with songs not analysed yet.
- [ ] get_transition, set_transition (assistant mark set; a hand-made one refused without `replace`), preview_transition.
- [ ] Song, queue, list and mix cards in real Claude: each fills itself once; a queue row jumps to the song; a list row plays it.
- [ ] card_player called with `shown` for now_playing, or with toggle, next, previous or seek: the action works, and no player card comes back.

Behaviour:
- [ ] Setting off on the laptop gives the turned-off sentence; Tonearm closed gives the not-open sentence.
- [ ] Laptop closes mid-call: an error at once, not after 120 s.
- [ ] Two Windows devices online: the one playing answers.

The account switch:
- [ ] Turned on from the phone: the laptop's switch shows on after a sync, and cloud calls work.
- [ ] Turned off from the laptop: the next cloud call gets the turned-off sentence at once, before the phone has synced; no command reaches any device.
- [ ] Off then on again: the connected assistant works with no new sign-in.
- [ ] A device that had `mcp-on` = 1 before the update starts the account on; an account with neither starts off.
- [ ] Signed out: the local server follows the device's own switch; signed in, it follows the account switch.
- [ ] The local server still works signed out in the same release, with the cloud connector added beside it.

Phone fallback, with the laptop closed and the account switch on (nothing turned on on the phone itself):
- [ ] control play and pause, including "Already playing." / "Already paused."; next and previous.
- [ ] Nothing in the phone's queue gives "Nothing is in the queue."
- [ ] set_volume gives "The device playing keeps its volume to itself."
- [ ] add_to_queue, with and without next, for ids from earlier in the chat: rows show their title and cover on the phone. 51 ids are refused. With mix, nothing is queued and the sentence says why.
- [ ] Any other tool gives the "needs Tonearm on a Windows computer" sentence naming the phone.
- [ ] An Android build too old to say `assistant: "basic"`: the not-open sentence; no command reaches it.
- [ ] The phone asleep with the network gone gives "Sent to <phone>." after 3 s, not a hang.
- [ ] A Windows device comes online: calls go to it again.
- [ ] A chat with cards left open for an hour makes no requests. Check the hub's request count.
- [ ] After a day of normal use, Cloudflare's daily counts match the estimate within 2×.

## What can't stay identical
- The laptop must be signed in to a Tonearm account and online. The local
  server works signed out and offline.
- Each call takes about 50 to 150 ms longer.
- Setup becomes a URL and a sign-in instead of an exe path. It also works
  from Claude on the web and the phone, so anyone holding the token can
  control the account's devices, hence revoking and the account switch.
- One switch for the account, where today each Windows device has its own.
  With it on, every device on the account can be controlled.
- No player card: now_playing and play answer in text only (see "Cards").
- New: with the laptop off, the phone takes play, pause, skip and queueing
  (see "Phone fallback").
