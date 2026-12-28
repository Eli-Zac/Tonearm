// Friends (docs/friends.md): a profile per account (@username, display name,
// picture), friend requests, Friend activity (what each friend plays), and
// Party invites and asks to join between friends.
//
// What reaches a device live goes through Tonearm Connect: this file tells a
// friend's ConnectHub (POST /push), and the hub passes the message to every
// device of that account that is connected. Messages pushed:
//   friend          {friend}  a friend's activity or Party changed
//   friend_request  {from}    someone asked to be friends
//   friends_changed           the friends or requests changed; fetch them again
//   party_invite    {ask}     a friend invites this account to their Party
//   join_ask        {ask}     a friend asks to join the Party this account hosts
//   ask_answered    {id, let_in, from, party?}  the host's answer to an ask
//   ask_gone        {id}      an invite or ask was answered on another device

export interface FriendsEnv {
  DB: any; // D1Database
  CONNECT: any; // DurableObjectNamespace of ConnectHub
  PARTY: any; // DurableObjectNamespace of PartyRoom
  BASE_HOST: string;
  PARTY_LINK: string;
}

export interface FriendsSession {
  account_id: string;
  device_id: string;
}

const MAX_PICTURE = 64 * 1024;
const MAX_NAME = 40;
const USERNAME_GAP_MS = 7 * 24 * 3_600_000; // least time between username changes
const DECLINED_MS = 7 * 24 * 3_600_000; // a declined request can't be sent again for this long
const REQUESTS_PER_DAY = 30;
const MAX_FRIENDS = 500;
const ASK_LIFE_MS = 30 * 60_000;
const ASKS_PER_HOUR = 30;
const SEARCH_RESULTS = 10;
// Lowercase letters, digits, _ and ., 3 to 20 long, not starting or ending with a dot.
const USERNAME = /^[a-z0-9_][a-z0-9_.]{1,18}[a-z0-9_]$/;
const RESERVED = new Set([
  "admin", "administrator", "api", "app", "help", "me", "mod", "moderator", "official", "party",
  "root", "settings", "staff", "support", "system", "team", "tonearm", "u", "user", "users",
]);

class Oops extends Error {
  constructor(public status: number, message: string) {
    super(message);
  }
}

const json = (body: unknown, status = 200, extra: Record<string, string> = {}) =>
  new Response(JSON.stringify(body), {
    status,
    headers: { "content-type": "application/json", "cache-control": "no-store", ...extra },
  });

async function body(req: Request): Promise<any> {
  if (Number(req.headers.get("content-length") ?? 0) > 16 * 1024) throw new Oops(413, "too large");
  try {
    const value = await req.json();
    if (value && typeof value === "object") return value;
  } catch {}
  throw new Oops(400, "send a JSON object");
}

async function sha256hex(bytes: Uint8Array): Promise<string> {
  const hash = new Uint8Array(await crypto.subtle.digest("SHA-256", bytes));
  return [...hash].map((b) => b.toString(16).padStart(2, "0")).join("");
}

/** A username as typed (with or without @, any case), or a reason it can't be one. */
export function cleanUsername(value: unknown): string {
  const name = String(value ?? "").trim().replace(/^@/, "").toLowerCase();
  if (name.length < 3) throw new Oops(400, "a username needs at least 3 characters");
  if (name.length > 20) throw new Oops(400, "a username can have at most 20 characters");
  if (!USERNAME.test(name) || name.includes("..")) {
    throw new Oops(400, "a username can have letters, numbers, _ and . (not at the start or end)");
  }
  if (RESERVED.has(name)) throw new Oops(409, "that username is taken");
  return name;
}

function cleanDisplayName(value: unknown): string {
  // Control characters out, runs of spaces as one.
  const name = String(value ?? "").replace(/[\u0000-\u001f\u007f]/g, "").replace(/\s+/g, " ").trim();
  if (!name) throw new Oops(400, "give a name");
  return [...name].slice(0, MAX_NAME).join("");
}

/** The two accounts of a friendship in the order they are stored. */
const pair = (x: string, y: string): [string, string] => (x < y ? [x, y] : [y, x]);

const siteOrigin = (env: FriendsEnv) => new URL(env.PARTY_LINK).origin;
const friendLink = (env: FriendsEnv, username: string) => `${siteOrigin(env)}/u/${username}`;
const partyLink = (env: FriendsEnv, code: string) => `${env.PARTY_LINK}${code}`;

const PROFILE_COLUMNS =
  "account_id, username, display_name, picture_hash, sharing, private_until, username_changed, lastfm_user, show_lastfm";

/** A Last.fm username as Last.fm allows them (2 to 15 letters, digits, _ and -), or null for none. */
function cleanLastfmUser(name: unknown): string | null {
  if (name === null || name === "") return null;
  const value = String(name ?? "").trim();
  if (!/^[A-Za-z][A-Za-z0-9_-]{1,14}$/.test(value)) throw new Oops(400, "that isn't a Last.fm username");
  return value;
}

/** The Last.fm username friends may read stats for, or null. */
const lastfmShown = (row: any) => (row.show_lastfm && row.lastfm_user ? row.lastfm_user : null);

async function profileOf(env: FriendsEnv, accountId: string): Promise<any | null> {
  return env.DB.prepare(`SELECT ${PROFILE_COLUMNS} FROM profiles WHERE account_id = ?`).bind(accountId).first();
}

async function needProfile(env: FriendsEnv, accountId: string): Promise<any> {
  const me = await profileOf(env, accountId);
  if (!me) throw new Oops(409, "pick a username first");
  return me;
}

/** Many rows by account id, in chunks (D1 binds at most 100 values). */
async function byAccount(env: FriendsEnv, sql: string, ids: string[]): Promise<Map<string, any>> {
  const out = new Map<string, any>();
  for (let i = 0; i < ids.length; i += 90) {
    const chunk = ids.slice(i, i + 90);
    const { results } = await env.DB.prepare(sql.replace("(?)", `(${chunk.map(() => "?").join(", ")})`))
      .bind(...chunk)
      .all();
    for (const row of results) out.set(row.account_id, row);
  }
  return out;
}

function pictureUrl(env: FriendsEnv, row: any): string | null {
  return row?.picture_hash ? `https://${env.BASE_HOST}/v1/pictures/${row.account_id}?v=${row.picture_hash}` : null;
}

/** What anyone may see of a profile. */
function publicView(env: FriendsEnv, row: any) {
  return {
    account_id: row.account_id,
    username: row.username,
    display_name: row.display_name,
    picture: pictureUrl(env, row),
  };
}

/** Whether an account shows what it plays (and its Party) to friends now. */
const shows = (row: any, now: number) => row.sharing !== 0 && !(row.private_until && row.private_until > now);

function activityView(row: any) {
  if (!row) return null;
  let song: any = null;
  try {
    song = JSON.parse(row.song);
  } catch {}
  return song ? { song, playing: row.playing === 1, at: row.at } : null;
}

const partyView = (env: FriendsEnv, row: any) =>
  row ? { code: row.code, name: row.name, link: partyLink(env, row.code) } : null;

/** A friend as Friend activity shows them. */
function friendView(env: FriendsEnv, profile: any, activity: any, hosting: any, now: number) {
  const visible = shows(profile, now);
  return {
    ...publicView(env, profile),
    activity: visible ? activityView(activity) : null,
    party: visible ? partyView(env, hosting) : null,
    // Their Last.fm name, for their stats, when they share them.
    lastfm: lastfmShown(profile),
  };
}

async function viewOf(env: FriendsEnv, accountId: string) {
  const profile = await profileOf(env, accountId);
  if (!profile) return null;
  const [activity, hosting] = await Promise.all([
    env.DB.prepare("SELECT * FROM activity WHERE account_id = ?").bind(accountId).first(),
    env.DB.prepare("SELECT * FROM hosting WHERE account_id = ?").bind(accountId).first(),
  ]);
  return friendView(env, profile, activity, hosting, Date.now());
}

async function friendIds(env: FriendsEnv, accountId: string): Promise<string[]> {
  const { results } = await env.DB.prepare(
    "SELECT CASE WHEN a = ?1 THEN b ELSE a END AS id FROM friends WHERE (a = ?1 OR b = ?1) AND status = 'accepted'",
  )
    .bind(accountId)
    .all();
  return results.map((r: any) => r.id);
}

async function friendship(env: FriendsEnv, x: string, y: string): Promise<any | null> {
  const [a, b] = pair(x, y);
  return env.DB.prepare("SELECT * FROM friends WHERE a = ? AND b = ?").bind(a, b).first();
}

async function needFriends(env: FriendsEnv, x: string, y: string) {
  const row = await friendship(env, x, y);
  if (row?.status !== "accepted") throw new Oops(403, "you aren't friends");
}

/** How `me` stands with another account: friends, sent, received or none. */
function standing(row: any, me: string): string {
  if (!row) return "none";
  if (row.status === "accepted") return "friends";
  if (row.status === "pending") return row.requester === me ? "sent" : "received";
  return "none";
}

/** Passes a message to every connected device of an account. Never fails the caller. */
export async function push(env: FriendsEnv, accountId: string, message: unknown): Promise<void> {
  try {
    await env.CONNECT.get(env.CONNECT.idFromName(accountId)).fetch(
      new Request("https://connect/push", { method: "POST", body: JSON.stringify(message) }),
    );
  } catch (e) {
    console.error("pushing to an account's hub failed:", e);
  }
}

/** Tells an account's friends what it plays and hosts now. */
export async function pushActivity(env: FriendsEnv, accountId: string): Promise<void> {
  const view = await viewOf(env, accountId);
  if (!view) return;
  const ids = await friendIds(env, accountId);
  await Promise.all(ids.map((id) => push(env, id, { type: "friend", friend: view })));
}

/**
 * From an account's ConnectHub when what it plays changed: `now` is the song
 * (`friendSong` in connect.ts) and whether it plays, or null
 * once nothing plays (the last song is kept, as stopped).
 */
export async function recordActivity(
  env: FriendsEnv,
  accountId: string,
  now: { song: unknown; playing: boolean } | null,
): Promise<void> {
  const at = Date.now();
  // Hidden (not sharing, a private session, stealth mode): nothing played
  // now is kept, so it can't show once they are seen again.
  const profile = await profileOf(env, accountId);
  if (now && profile && !shows(profile, at)) return;
  if (now) {
    // The app only opened, with a song left paused, is no listening.
    if (!now.playing && !(await env.DB.prepare("SELECT 1 FROM activity WHERE account_id = ?").bind(accountId).first())) return;
    await env.DB.prepare(
      `INSERT INTO activity (account_id, song, playing, at) VALUES (?, ?, ?, ?)
       ON CONFLICT(account_id) DO UPDATE SET song = excluded.song, playing = excluded.playing,
         at = CASE WHEN excluded.playing = 1 OR activity.playing = 1 THEN excluded.at ELSE activity.at END`,
    )
      .bind(accountId, JSON.stringify(now.song), now.playing ? 1 : 0, at)
      .run();
  } else {
    const done = await env.DB.prepare("UPDATE activity SET playing = 0, at = ? WHERE account_id = ? AND playing = 1")
      .bind(at, accountId)
      .run();
    if (!done.meta.changes) return;
  }
  // Only accounts with a profile have friends to tell.
  if (profile) await pushActivity(env, accountId);
}

/** A Party started: friends can see it and ask to join. */
export async function partyStarted(env: FriendsEnv, accountId: string, code: string, name: string): Promise<void> {
  await env.DB.prepare(
    `INSERT INTO hosting (account_id, code, name, started) VALUES (?, ?, ?, ?)
     ON CONFLICT(account_id) DO UPDATE SET code = excluded.code, name = excluded.name, started = excluded.started`,
  )
    .bind(accountId, code, name, Date.now())
    .run();
  await pushActivity(env, accountId);
}

/** A Party ended: it goes from its host's friends' lists, with any asks for it. */
export async function partyEnded(env: FriendsEnv, code: string): Promise<void> {
  const row = await env.DB.prepare("DELETE FROM hosting WHERE code = ? RETURNING account_id").bind(code).first();
  await env.DB.prepare("DELETE FROM asks WHERE code = ?").bind(code).run();
  if (row) await pushActivity(env, row.account_id);
}

/** The Party an account hosts, if its room still has it. */
async function liveParty(env: FriendsEnv, accountId: string): Promise<any | null> {
  const row = await env.DB.prepare("SELECT * FROM hosting WHERE account_id = ?").bind(accountId).first();
  if (!row) return null;
  try {
    const answer = await env.PARTY.get(env.PARTY.idFromName(row.code)).fetch(new Request("https://party/summary"));
    if (answer.ok) return row;
  } catch {}
  // The room has it no more: it ended without saying so.
  await env.DB.prepare("DELETE FROM hosting WHERE account_id = ? AND code = ?").bind(accountId, row.code).run();
  return null;
}

// ---- Profile ----

// GET /v1/profile
async function getProfile(s: FriendsSession, env: FriendsEnv): Promise<Response> {
  const me = await profileOf(env, s.account_id);
  if (!me) return json({ username: null });
  return json({
    ...publicView(env, me),
    sharing: me.sharing !== 0,
    private_until: me.private_until ?? null,
    lastfm_user: me.lastfm_user ?? null,
    show_lastfm: me.show_lastfm !== 0,
    link: friendLink(env, me.username),
    // When the username may next change, if not now.
    username_change_at: me.username_changed ? me.username_changed + USERNAME_GAP_MS : null,
  });
}

// PUT /v1/profile {username?, display_name?, sharing?, private_until?, lastfm_user?, show_lastfm?}
async function putProfile(s: FriendsSession, env: FriendsEnv, req: Request): Promise<Response> {
  const input = await body(req);
  const now = Date.now();
  const me = await profileOf(env, s.account_id);
  try {
    if (!me) {
      const username = cleanUsername(input.username);
      const name = cleanDisplayName(input.display_name ?? username);
      await env.DB.prepare(
        "INSERT INTO profiles (account_id, username, display_name, sharing, created) VALUES (?, ?, ?, ?, ?)",
      )
        .bind(s.account_id, username, name, input.sharing === false ? 0 : 1, now)
        .run();
    } else {
      const sets: string[] = [];
      const values: unknown[] = [];
      if (input.username !== undefined) {
        const username = cleanUsername(input.username);
        if (username !== me.username) {
          if (me.username_changed && now - me.username_changed < USERNAME_GAP_MS) {
            throw new Oops(429, "a username can only change once a week");
          }
          sets.push("username = ?", "username_changed = ?");
          values.push(username, now);
        }
      }
      if (input.display_name !== undefined) {
        sets.push("display_name = ?");
        values.push(cleanDisplayName(input.display_name));
      }
      if (input.sharing !== undefined) {
        sets.push("sharing = ?");
        values.push(input.sharing ? 1 : 0);
      }
      if (input.private_until !== undefined) {
        const until = input.private_until === null ? null : Number(input.private_until);
        sets.push("private_until = ?");
        values.push(until && until > now ? Math.min(until, now + 7 * 24 * 3_600_000) : null);
      }
      if (input.lastfm_user !== undefined) {
        sets.push("lastfm_user = ?");
        values.push(cleanLastfmUser(input.lastfm_user));
      }
      if (input.show_lastfm !== undefined) {
        sets.push("show_lastfm = ?");
        values.push(input.show_lastfm ? 1 : 0);
      }
      if (sets.length) {
        await env.DB.prepare(`UPDATE profiles SET ${sets.join(", ")} WHERE account_id = ?`)
          .bind(...values, s.account_id)
          .run();
      }
    }
  } catch (e: any) {
    if (String(e?.message ?? "").includes("UNIQUE")) throw new Oops(409, "that username is taken");
    throw e;
  }
  await pushActivity(env, s.account_id);
  return getProfile(s, env);
}

// PUT /v1/profile/picture  (body: the picture, image/jpeg or image/webp, at most 64 KB)
async function putPicture(s: FriendsSession, env: FriendsEnv, req: Request): Promise<Response> {
  await needProfile(env, s.account_id);
  if (Number(req.headers.get("content-length") ?? 0) > MAX_PICTURE) throw new Oops(413, "the picture is too large");
  const bytes = new Uint8Array(await req.arrayBuffer());
  if (!bytes.length) throw new Oops(400, "send a picture");
  if (bytes.length > MAX_PICTURE) throw new Oops(413, "the picture is too large");
  const ascii = (from: number, to: number) => String.fromCharCode(...bytes.slice(from, to));
  let type: string;
  if (bytes[0] === 0xff && bytes[1] === 0xd8 && bytes[2] === 0xff) type = "image/jpeg";
  else if (ascii(0, 4) === "RIFF" && ascii(8, 12) === "WEBP") type = "image/webp";
  else throw new Oops(415, "send a JPEG or WebP picture");
  const hash = (await sha256hex(bytes)).slice(0, 16);
  await env.DB.prepare("UPDATE profiles SET picture = ?, picture_type = ?, picture_hash = ? WHERE account_id = ?")
    .bind(bytes, type, hash, s.account_id)
    .run();
  await pushActivity(env, s.account_id);
  return getProfile(s, env);
}

// DELETE /v1/profile/picture
async function deletePicture(s: FriendsSession, env: FriendsEnv): Promise<Response> {
  await env.DB.prepare("UPDATE profiles SET picture = NULL, picture_type = NULL, picture_hash = NULL WHERE account_id = ?")
    .bind(s.account_id)
    .run();
  await pushActivity(env, s.account_id);
  return getProfile(s, env);
}

// GET /v1/pictures/<account>?v=<hash>  (open, so image loaders need no sign-in)
async function getPicture(env: FriendsEnv, accountId: string, url: URL): Promise<Response> {
  const row = await env.DB.prepare("SELECT picture, picture_type, picture_hash FROM profiles WHERE account_id = ?")
    .bind(accountId)
    .first();
  if (!row?.picture) return json({ error: "no picture" }, 404);
  // A versioned address never changes what it shows.
  const versioned = url.searchParams.get("v") === row.picture_hash;
  return new Response(new Uint8Array(row.picture), {
    headers: {
      "content-type": row.picture_type ?? "application/octet-stream",
      "cache-control": versioned ? "public, max-age=31536000, immutable" : "public, max-age=300",
      "access-control-allow-origin": "*",
    },
  });
}

// GET /v1/users/<username>  (open: the friend link's page shows it; signed in, it also says how you stand)
async function getUser(env: FriendsEnv, username: string, s: FriendsSession | null): Promise<Response> {
  let name: string;
  try {
    name = cleanUsername(username);
  } catch {
    throw new Oops(404, "no such user");
  }
  const row = await env.DB.prepare(`SELECT ${PROFILE_COLUMNS} FROM profiles WHERE username = ?`).bind(name).first();
  if (!row) throw new Oops(404, "no such user");
  const view: any = publicView(env, row);
  if (s) {
    view.you = row.account_id === s.account_id;
    view.friend = view.you ? "none" : standing(await friendship(env, s.account_id, row.account_id), s.account_id);
  }
  return json(view, 200, { "access-control-allow-origin": "*" });
}

// GET /v1/users?q=<start of a username>
async function searchUsers(s: FriendsSession, env: FriendsEnv, url: URL): Promise<Response> {
  const q = String(url.searchParams.get("q") ?? "").trim().replace(/^@/, "").toLowerCase();
  if (q.length < 2 || !/^[a-z0-9_.]+$/.test(q)) return json({ users: [] });
  const { results } = await env.DB.prepare(
    `SELECT ${PROFILE_COLUMNS} FROM profiles WHERE username >= ? AND username < ? AND account_id != ? ORDER BY username LIMIT ?`,
  )
    // Every username starting with q sorts between q and q followed by the highest character.
    .bind(q, `${q}\u{10ffff}`, s.account_id, SEARCH_RESULTS)
    .all();
  const friendships = await Promise.all(results.map((r: any) => friendship(env, s.account_id, r.account_id)));
  return json({
    users: results.map((r: any, i: number) => ({ ...publicView(env, r), friend: standing(friendships[i], s.account_id) })),
  });
}

// ---- Friends ----

function askView(env: FriendsEnv, row: any, from: any, party: any) {
  return {
    id: row.id,
    kind: row.kind,
    from: publicView(env, from),
    party: { code: row.code, name: party?.name ?? "", link: partyLink(env, row.code) },
    created: row.created,
  };
}

// GET /v1/friends  ->  {friends, incoming, outgoing, asks}
async function listFriends(s: FriendsSession, env: FriendsEnv): Promise<Response> {
  const me = s.account_id;
  const now = Date.now();
  const { results: rows } = await env.DB.prepare(
    "SELECT * FROM friends WHERE (a = ?1 OR b = ?1) AND status IN ('accepted', 'pending')",
  )
    .bind(me)
    .all();
  await env.DB.prepare("DELETE FROM asks WHERE created < ?").bind(now - ASK_LIFE_MS).run();
  const { results: asks } = await env.DB.prepare("SELECT * FROM asks WHERE to_account = ? ORDER BY created").bind(me).all();

  const other = (r: any) => (r.a === me ? r.b : r.a);
  const ids = [...new Set([...rows.map(other), ...asks.map((a: any) => a.from_account)])];
  const profiles = await byAccount(env, `SELECT ${PROFILE_COLUMNS} FROM profiles WHERE account_id IN (?)`, ids);
  const accepted = rows.filter((r: any) => r.status === "accepted").map(other);
  const activity = await byAccount(env, "SELECT * FROM activity WHERE account_id IN (?)", accepted);
  const hosting = await byAccount(env, "SELECT * FROM hosting WHERE account_id IN (?)", accepted);
  const myHosting = await env.DB.prepare("SELECT * FROM hosting WHERE account_id = ?").bind(me).first();

  const friends = accepted
    .filter((id: string) => profiles.has(id))
    .map((id: string) => friendView(env, profiles.get(id), activity.get(id), hosting.get(id), now));
  // Playing first, then the most recent, then by name.
  friends.sort(
    (x: any, y: any) =>
      Number(y.activity?.playing ?? false) - Number(x.activity?.playing ?? false) ||
      (y.activity?.at ?? 0) - (x.activity?.at ?? 0) ||
      x.display_name.localeCompare(y.display_name),
  );
  const requests = (incoming: boolean) =>
    rows
      .filter((r: any) => r.status === "pending" && (r.requester !== me) === incoming && profiles.has(other(r)))
      .map((r: any) => ({ ...publicView(env, profiles.get(other(r))), at: r.updated }));
  return json({
    friends,
    incoming: requests(true),
    outgoing: requests(false),
    asks: asks
      .filter((a: any) => profiles.has(a.from_account))
      .map((a: any) =>
        askView(env, a, profiles.get(a.from_account), a.kind === "ask" ? myHosting : hosting.get(a.from_account)),
      ),
  });
}

// POST /v1/friends {username}: asks to be friends, or accepts their request.
async function addFriend(s: FriendsSession, env: FriendsEnv, req: Request): Promise<Response> {
  const me = await needProfile(env, s.account_id);
  const name = cleanUsername((await body(req)).username);
  const them = await env.DB.prepare(`SELECT ${PROFILE_COLUMNS} FROM profiles WHERE username = ?`).bind(name).first();
  if (!them) throw new Oops(404, "no one has that username");
  if (them.account_id === me.account_id) throw new Oops(400, "that's you");
  const now = Date.now();
  const [a, b] = pair(me.account_id, them.account_id);
  const row = await friendship(env, me.account_id, them.account_id);

  if (row?.status === "accepted") return json({ friend: "friends" });
  if (row?.status === "pending" && row.requester === me.account_id) return json({ friend: "sent" });
  if (row?.status === "pending") {
    // They asked first: this accepts.
    await env.DB.prepare("UPDATE friends SET status = 'accepted', updated = ? WHERE a = ? AND b = ?").bind(now, a, b).run();
    await Promise.all([
      push(env, them.account_id, { type: "friends_changed" }),
      push(env, me.account_id, { type: "friends_changed" }),
    ]);
    return json({ friend: "friends" });
  }
  if (row?.status === "declined" && row.requester === me.account_id && now - row.updated < DECLINED_MS) {
    throw new Oops(429, "you can't ask them again yet");
  }

  const count = await env.DB.prepare(
    "SELECT COUNT(*) AS n FROM friends WHERE (a = ?1 OR b = ?1) AND status = 'accepted'",
  )
    .bind(me.account_id)
    .first();
  if (count.n >= MAX_FRIENDS) throw new Oops(403, "you have as many friends as Tonearm allows");
  await env.DB.prepare("DELETE FROM friend_sends WHERE at < ?").bind(now - 86_400_000).run();
  const sent = await env.DB.prepare("SELECT COUNT(*) AS n FROM friend_sends WHERE account_id = ?").bind(me.account_id).first();
  if (sent.n >= REQUESTS_PER_DAY) throw new Oops(429, "too many friend requests today; try again tomorrow");

  await env.DB.batch([
    env.DB.prepare(
      `INSERT INTO friends (a, b, requester, status, updated) VALUES (?, ?, ?, 'pending', ?)
       ON CONFLICT(a, b) DO UPDATE SET requester = excluded.requester, status = 'pending', updated = excluded.updated`,
    ).bind(a, b, me.account_id, now),
    env.DB.prepare("INSERT INTO friend_sends (account_id, at) VALUES (?, ?)").bind(me.account_id, now),
  ]);
  await Promise.all([
    push(env, them.account_id, { type: "friend_request", from: publicView(env, me) }),
    push(env, me.account_id, { type: "friends_changed" }),
  ]);
  return json({ friend: "sent" });
}

// DELETE /v1/friends/<account>: declines their request, takes back yours, or ends a friendship.
// With ?decline, only declines a request still waiting: a request already
// accepted on another device (a stale notification) stays a friendship.
// -> {ok, friend}: how the two stand after ("friends" when nothing changed).
async function removeFriend(s: FriendsSession, env: FriendsEnv, other: string, declineOnly = false): Promise<Response> {
  const me = s.account_id;
  const row = await friendship(env, me, other);
  if (!row || row.status === "declined") return json({ ok: true, friend: "none" });
  if (declineOnly && !(row.status === "pending" && row.requester === other)) {
    return json({ ok: true, friend: row.status === "accepted" ? "friends" : "sent" });
  }
  const [a, b] = pair(me, other);
  if (row.status === "pending" && row.requester === other) {
    // Declined: kept for a while so it can't be sent again at once.
    await env.DB.prepare("UPDATE friends SET status = 'declined', updated = ? WHERE a = ? AND b = ?")
      .bind(Date.now(), a, b)
      .run();
  } else {
    await env.DB.prepare("DELETE FROM friends WHERE a = ? AND b = ?").bind(a, b).run();
  }
  await env.DB.prepare(
    "DELETE FROM asks WHERE (from_account = ?1 AND to_account = ?2) OR (from_account = ?2 AND to_account = ?1)",
  )
    .bind(me, other)
    .run();
  await Promise.all([push(env, other, { type: "friends_changed" }), push(env, me, { type: "friends_changed" })]);
  return json({ ok: true });
}

/** Sends an invite or an ask, after the limits: one live per pair and kind, ASKS_PER_HOUR in all. */
async function sendAsk(env: FriendsEnv, kind: string, from: any, to: string, party: any): Promise<Response> {
  const now = Date.now();
  await env.DB.prepare("DELETE FROM asks WHERE created < ?").bind(now - ASK_LIFE_MS).run();
  const recent = await env.DB.prepare("SELECT COUNT(*) AS n FROM asks WHERE from_account = ? AND created > ?")
    .bind(from.account_id, now - 3_600_000)
    .first();
  if (recent.n >= ASKS_PER_HOUR) throw new Oops(429, "too many invites; wait a while");
  // Sent again: the old one goes, so only one shows.
  const old = await env.DB.prepare("DELETE FROM asks WHERE kind = ? AND from_account = ? AND to_account = ? RETURNING id")
    .bind(kind, from.account_id, to)
    .all();
  const row = { id: crypto.randomUUID(), kind, from_account: from.account_id, to_account: to, code: party.code, created: now };
  await env.DB.prepare("INSERT INTO asks (id, kind, from_account, to_account, code, created) VALUES (?, ?, ?, ?, ?, ?)")
    .bind(row.id, row.kind, row.from_account, row.to_account, row.code, row.created)
    .run();
  for (const gone of old.results) await push(env, to, { type: "ask_gone", id: gone.id });
  await push(env, to, { type: kind === "invite" ? "party_invite" : "join_ask", ask: askView(env, row, from, party) });
  return json({ ok: true, id: row.id });
}

// POST /v1/friends/<account>/invite: invites a friend to the Party you host.
async function invite(s: FriendsSession, env: FriendsEnv, other: string): Promise<Response> {
  const me = await needProfile(env, s.account_id);
  await needFriends(env, me.account_id, other);
  const party = await liveParty(env, me.account_id);
  if (!party) throw new Oops(409, "start a Party first");
  return sendAsk(env, "invite", me, other, party);
}

// POST /v1/friends/<account>/ask: asks to join the Party a friend hosts.
async function askToJoin(s: FriendsSession, env: FriendsEnv, other: string): Promise<Response> {
  const me = await needProfile(env, s.account_id);
  await needFriends(env, me.account_id, other);
  const host = await profileOf(env, other);
  const party = host && shows(host, Date.now()) ? await liveParty(env, other) : null;
  if (!party) throw new Oops(409, "they aren't hosting a Party now");
  return sendAsk(env, "ask", me, other, party);
}

// POST /v1/asks/<id> {answer}: to an ask, "let_in" or "decline"; to an invite, "join" or "dismiss".
async function answer(s: FriendsSession, env: FriendsEnv, id: string, req: Request): Promise<Response> {
  const reply = String((await body(req)).answer ?? "");
  const row = await env.DB.prepare("DELETE FROM asks WHERE id = ? AND to_account = ? RETURNING *")
    .bind(id, s.account_id)
    .first();
  if (!row) throw new Oops(404, "that has gone");
  // This account's other devices drop their popup.
  await push(env, s.account_id, { type: "ask_gone", id });
  if (row.kind !== "ask") return json({ ok: true });

  const me = await needProfile(env, s.account_id);
  if (reply === "let_in") {
    const party = await liveParty(env, s.account_id);
    if (!party || party.code !== row.code) throw new Oops(409, "that Party has ended");
    await push(env, row.from_account, {
      type: "ask_answered",
      id,
      let_in: true,
      from: publicView(env, me),
      party: partyView(env, party),
    });
  } else {
    await push(env, row.from_account, { type: "ask_answered", id, let_in: false, from: publicView(env, me) });
  }
  return json({ ok: true });
}

// ---- Routes ----

async function guard(work: () => Promise<Response | null>): Promise<Response | null> {
  try {
    return await work();
  } catch (e) {
    if (e instanceof Oops) return json({ error: e.message }, e.status, { "access-control-allow-origin": "*" });
    throw e;
  }
}

/** Open routes: pictures, and looking a username up (for the friend link's page). */
export function openRoute(req: Request, env: FriendsEnv, path: string, s: FriendsSession | null): Promise<Response | null> {
  return guard(async () => {
    const url = new URL(req.url);
    const picture = path.match(/^\/v1\/pictures\/([^/]+)$/);
    if (picture && req.method === "GET") return getPicture(env, decodeURIComponent(picture[1]), url);
    const user = path.match(/^\/v1\/users\/([^/]+)$/);
    if (user && req.method === "OPTIONS") {
      return new Response(null, {
        status: 204,
        headers: { "access-control-allow-origin": "*", "access-control-allow-methods": "GET", "access-control-max-age": "86400" },
      });
    }
    if (user && req.method === "GET") return getUser(env, decodeURIComponent(user[1]), s);
    return null;
  });
}

/** Signed-in routes. */
export function route(req: Request, env: FriendsEnv, path: string, s: FriendsSession): Promise<Response | null> {
  return guard(async () => {
    const method = req.method;
    const url = new URL(req.url);
    if (path === "/v1/profile" && method === "GET") return getProfile(s, env);
    if (path === "/v1/profile" && method === "PUT") return putProfile(s, env, req);
    if (path === "/v1/profile/picture" && method === "PUT") return putPicture(s, env, req);
    if (path === "/v1/profile/picture" && method === "DELETE") return deletePicture(s, env);
    if (path === "/v1/users" && method === "GET") return searchUsers(s, env, url);
    if (path === "/v1/friends" && method === "GET") return listFriends(s, env);
    if (path === "/v1/friends" && method === "POST") return addFriend(s, env, req);
    const friend = path.match(/^\/v1\/friends\/([^/]+)(\/invite|\/ask)?$/);
    if (friend) {
      const other = decodeURIComponent(friend[1]);
      if (!friend[2] && method === "DELETE") return removeFriend(s, env, other, url.searchParams.has("decline"));
      if (friend[2] === "/invite" && method === "POST") return invite(s, env, other);
      if (friend[2] === "/ask" && method === "POST") return askToJoin(s, env, other);
    }
    const ask = path.match(/^\/v1\/asks\/([^/]+)$/);
    if (ask && method === "POST") return answer(s, env, decodeURIComponent(ask[1]), req);
    return null;
  });
}
