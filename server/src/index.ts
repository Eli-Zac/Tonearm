// Tonearm's account server: email-code sign-in, a device list, and settings
// shared by an account's devices. Plain JSON over HTTPS under /v1.
import { sendMail, type MailEnv } from "./mail";
import { PartyRoom, partyCode, cleanPartyCode } from "./party";

import { ConnectHub } from "./connect";
import * as discord from "./discord";
import * as friends from "./friends";
import * as transitions from "./transitions";
import * as admin from "./admin";
import * as liveDj from "./live-dj";
import * as listening from "./listening";
import * as voiceMaps from "./voice-maps";
import * as mixReports from "./mix-reports";
import * as mixLibrary from "./mix-library";
import * as mixLessons from "./mix-lessons";
import * as assistants from "./assistants";

export { PartyRoom, ConnectHub };

interface Env extends MailEnv, discord.DiscordEnv, friends.FriendsEnv, transitions.TransitionsEnv, admin.AdminEnv, mixReports.MixReportsEnv, liveDj.LiveDjEnv, listening.ListeningEnv, voiceMaps.VoiceMapsEnv, assistants.AssistantsEnv {
  DB: any; // D1Database
  PARTY: any; // DurableObjectNamespace of PartyRoom
  CONNECT: any; // DurableObjectNamespace of ConnectHub
  BASE_HOST: string;
  PARTY_LINK: string;
  TRANSITION_LINK: string;
  WRITES: { limit(o: { key: string }): Promise<{ success: boolean }> }; // wrangler.jsonc "ratelimits"
  PAIR_TRIES: Env["WRITES"];
  PARTY_TRIES: Env["WRITES"];
}

const CODE_TTL_MS = 10 * 60_000;
const CODE_TRIES = 5;
const CODE_GAP_MS = 30_000; // least time between codes to one address
const CODES_PER_HOUR = 5;
const SEEN_EVERY_MS = 5 * 60_000;
const MAX_BODY = 256 * 1024;
const DJ_REMAKES_PER_DAY = 5;
const MAX_KEY = 128;
const MAX_VALUE = 16 * 1024;
const MAX_CHANGES = 100;
// Settings, pins, playlists in mix mode and every transition made by hand.
const MAX_KEYS = 5000;

class Fail extends Error {
  constructor(public status: number, message: string) {
    super(message);
  }
}

const json = (body: unknown, status = 200) =>
  new Response(JSON.stringify(body), {
    status,
    headers: { "content-type": "application/json", "cache-control": "no-store" },
  });

async function sha256(text: string): Promise<string> {
  const bytes = new TextEncoder().encode(text);
  const hash = new Uint8Array(await crypto.subtle.digest("SHA-256", bytes));
  return [...hash].map((b) => b.toString(16).padStart(2, "0")).join("");
}

function token(): string {
  const bytes = crypto.getRandomValues(new Uint8Array(32));
  return btoa(String.fromCharCode(...bytes))
    .replace(/\+/g, "-")
    .replace(/\//g, "_")
    .replace(/=+$/, "");
}

function sixDigits(): string {
  // Rejection sampling, so every code is equally likely.
  const limit = 4294967296 - (4294967296 % 1000000);
  for (;;) {
    const n = crypto.getRandomValues(new Uint32Array(1))[0];
    if (n < limit) return String(n % 1000000).padStart(6, "0");
  }
}

function sameText(a: string, b: string): boolean {
  if (a.length !== b.length) return false;
  let diff = 0;
  for (let i = 0; i < a.length; i++) diff |= a.charCodeAt(i) ^ b.charCodeAt(i);
  return diff === 0;
}

async function body(req: Request, max = MAX_BODY): Promise<any> {
  const length = Number(req.headers.get("content-length") ?? 0);
  if (length > max) throw new Fail(413, "too large");
  try {
    const value = await req.json();
    if (value && typeof value === "object") return value;
  } catch {}
  throw new Fail(400, "send a JSON object");
}

function cleanEmail(value: unknown): string {
  const email = String(value ?? "").trim().toLowerCase();
  if (email.length > 254 || !/^[^\s@]+@[^\s@]+\.[^\s@]+$/.test(email)) {
    throw new Fail(400, "that doesn't look like an email address");
  }
  return email;
}

/** What a device says it is, for the list's icon: phone, tablet or computer. */
function deviceKind(value: unknown): string {
  const kind = String(value ?? "").toLowerCase();
  return kind === "phone" || kind === "tablet" ? kind : "computer";
}

/** What an app says it runs, from its `x-tonearm-client: <system> <version>` header. */
function clientOf(req: Request): { platform: string; version: string } | null {
  const [platform, version] = (req.headers.get("x-tonearm-client") ?? "").trim().split(/\s+/);
  if (!platform || !version || !/^(windows|mac|android|linux)$/.test(platform) || !/^[0-9A-Za-z.+-]{1,32}$/.test(version)) return null;
  return { platform, version };
}

interface Session {
  account_id: string;
  device_id: string;
  email: string;
}

async function session(req: Request, env: Env): Promise<Session> {
  const header = req.headers.get("authorization") ?? "";
  const given = header.startsWith("Bearer ") ? header.slice(7).trim() : "";
  if (!given) throw new Fail(401, "sign in first");
  const row = await env.DB.prepare(
    `SELECT d.id AS device_id, d.account_id, d.last_seen, d.platform, d.version, a.email
       FROM devices d JOIN accounts a ON a.id = d.account_id
      WHERE d.token_hash = ?`,
  )
    .bind(await sha256(given))
    .first();
  if (!row) throw new Fail(401, "this device is signed out");
  const now = Date.now();
  const client = clientOf(req);
  const moved = client && (client.platform !== row.platform || client.version !== row.version);
  if (moved) {
    await env.DB.prepare("UPDATE devices SET last_seen = ?, platform = ?, version = ? WHERE id = ?")
      .bind(now, client.platform, client.version, row.device_id)
      .run();
  } else if (now - row.last_seen > SEEN_EVERY_MS) {
    await env.DB.prepare("UPDATE devices SET last_seen = ? WHERE id = ?")
      .bind(now, row.device_id)
      .run();
  }
  return { account_id: row.account_id, device_id: row.device_id, email: row.email };
}

// POST /v1/auth/code {email}
async function requestCode(req: Request, env: Env): Promise<Response> {
  const email = cleanEmail((await body(req)).email);
  await sendSignInCode(env, email);
  return json({ ok: true, expires_in: CODE_TTL_MS / 1000 });
}

/** Emails a sign-in code to `email`, within the limits on how often. */
async function sendSignInCode(env: Env, email: string): Promise<void> {
  const now = Date.now();

  await env.DB.prepare("DELETE FROM code_sends WHERE at < ?").bind(now - 3_600_000).run();
  const recent = await env.DB.prepare(
    "SELECT COUNT(*) AS n, MAX(at) AS last FROM code_sends WHERE email = ?",
  )
    .bind(email)
    .first();
  if (recent.n >= CODES_PER_HOUR) throw new Fail(429, "too many codes; try again later");
  if (recent.last && now - recent.last < CODE_GAP_MS) {
    throw new Fail(429, "a code was just sent; wait a moment");
  }

  const code = sixDigits();
  await env.DB.batch([
    env.DB.prepare(
      `INSERT INTO codes (email, code_hash, expires, tries, sent) VALUES (?, ?, ?, 0, ?)
       ON CONFLICT(email) DO UPDATE SET code_hash = excluded.code_hash,
         expires = excluded.expires, tries = 0, sent = excluded.sent`,
    ).bind(email, await sha256(`${code}:${email}`), now + CODE_TTL_MS, now),
    env.DB.prepare("INSERT INTO code_sends (email, at) VALUES (?, ?)").bind(email, now),
  ]);

  try {
    await sendMail(
      env,
      email,
      "Your Tonearm sign-in code",
      `Your Tonearm code is ${code}.\n\nIt works for 10 minutes. If you didn't ask for it, ignore this email.`,
    );
  } catch (e) {
    console.error("sending the sign-in code failed:", e);
    throw new Fail(502, "couldn't send the email; try again");
  }
}

// POST /v1/auth/verify {email, code, device}
async function verifyCode(req: Request, env: Env): Promise<Response> {
  const input = await body(req);
  const email = cleanEmail(input.email);
  const name = String(input.device ?? "").trim().slice(0, 60) || "Device";
  const kind = deviceKind(input.kind);
  const model = String(input.model ?? "").trim().slice(0, 60);
  const now = Date.now();
  const account = { id: await checkSignInCode(env, email, String(input.code ?? "")) };
  const deviceId = crypto.randomUUID();
  const secret = token();
  await env.DB.prepare(
    "INSERT INTO devices (id, account_id, name, kind, model, token_hash, created, last_seen) VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
  )
    .bind(deviceId, account.id, name, kind, model, await sha256(secret), now, now)
    .run();
  return json({ token: secret, account_id: account.id, device_id: deviceId, email });
}

/**
 * Checks an emailed sign-in code and uses it up. The account's id, made
 * now if the address has none yet.
 */
async function checkSignInCode(env: Env, email: string, given: string): Promise<string> {
  const code = given.replace(/\s/g, "");
  const now = Date.now();
  const wrong = new Fail(400, "that code isn't right or has expired");

  const row = await env.DB.prepare("SELECT * FROM codes WHERE email = ?").bind(email).first();
  if (!row || row.expires < now || row.tries >= CODE_TRIES) throw wrong;
  await env.DB.prepare("UPDATE codes SET tries = tries + 1 WHERE email = ?").bind(email).run();
  if (!sameText(row.code_hash, await sha256(`${code}:${email}`))) throw wrong;
  await env.DB.prepare("DELETE FROM codes WHERE email = ?").bind(email).run();

  let account = await env.DB.prepare("SELECT id FROM accounts WHERE email = ?").bind(email).first();
  if (!account) {
    const id = crypto.randomUUID();
    await env.DB.prepare("INSERT INTO accounts (id, email, created) VALUES (?, ?, ?)")
      .bind(id, email, now)
      .run();
    account = { id };
  }
  return account.id;
}

const PAIR_TTL_MS = 5 * 60_000;
const PAIR_LIVE_MAX = 5; // codes an account can have open at once
// Wrong guesses across everyone, for guessing from many addresses at once:
// far more than people mistype. Each address has its own limit (`tryCode`).
const PAIR_FAILS_PER_MINUTE = 2000;
// 31 letters and digits with no look-alikes: 8 of them are about 40 bits.
const PAIR_ALPHABET = "ABCDEFGHJKMNPQRSTUVWXYZ23456789";

function pairCode(): string {
  const limit = 256 - (256 % PAIR_ALPHABET.length);
  let out = "";
  while (out.length < 8) {
    for (const b of crypto.getRandomValues(new Uint8Array(16))) {
      if (b < limit && out.length < 8) out += PAIR_ALPHABET[b % PAIR_ALPHABET.length];
    }
  }
  return out;
}

/** Holds back an address trying codes over and over, and nobody else. */
async function tryCode(req: Request, tries: Env["WRITES"]) {
  const ip = req.headers.get("cf-connecting-ip") ?? "";
  // One home or phone has a whole /64 of IPv6 addresses.
  const key = ip.includes(":") ? network(ip) : ip;
  if (tries && !(await tries.limit({ key })).success) throw new Fail(429, "too many codes tried; wait a minute");
}

/** The first four groups of an IPv6 address, its "::" written out. */
function network(ip: string): string {
  const [head, tail] = ip.split("::");
  const groups = head ? head.split(":") : [];
  if (tail !== undefined) {
    const after = tail ? tail.split(":") : [];
    while (groups.length + after.length < 8) groups.push("0");
    groups.push(...after);
  }
  return groups.slice(0, 4).join(":");
}

const pairKey = (code: string) => sha256(`pair:${code.toUpperCase().replace(/[^A-Z0-9]/g, "")}`);

// POST /v1/pair/start  (signed in)  ->  {code, expires_in}
async function startPairing(s: Session, env: Env): Promise<Response> {
  const now = Date.now();
  await env.DB.prepare("DELETE FROM pair_codes WHERE expires < ?").bind(now).run();
  const live = await env.DB.prepare("SELECT COUNT(*) AS n FROM pair_codes WHERE account_id = ?")
    .bind(s.account_id)
    .first();
  if (live.n >= PAIR_LIVE_MAX) throw new Fail(429, "too many open pairing codes; wait a few minutes");
  const code = pairCode();
  await env.DB.prepare("INSERT INTO pair_codes (code_hash, account_id, expires) VALUES (?, ?, ?)")
    .bind(await pairKey(code), s.account_id, now + PAIR_TTL_MS)
    .run();
  return json({ code: `${code.slice(0, 4)}-${code.slice(4)}`, expires_in: PAIR_TTL_MS / 1000 });
}

// POST /v1/pair/claim {code, device}  ->  the same answer as /v1/auth/verify
async function claimPairing(req: Request, env: Env): Promise<Response> {
  const input = await body(req);
  const name = String(input.device ?? "").trim().slice(0, 60) || "Device";
  const kind = deviceKind(input.kind);
  const model = String(input.model ?? "").trim().slice(0, 60);
  const now = Date.now();
  const wrong = new Fail(400, "that pairing code isn't right or has expired");
  await tryCode(req, env.PAIR_TRIES);

  await env.DB.prepare("DELETE FROM pair_fails WHERE at < ?").bind(now - 60_000).run();
  const fails = await env.DB.prepare("SELECT COUNT(*) AS n FROM pair_fails").first();
  if (fails.n >= PAIR_FAILS_PER_MINUTE) throw new Fail(429, "too many wrong codes; wait a minute");

  const hash = await pairKey(String(input.code ?? ""));
  // Taking the code and deleting it is one statement, so two devices can't both use it.
  const taken = await env.DB.prepare(
    "DELETE FROM pair_codes WHERE code_hash = ? AND expires >= ? RETURNING account_id",
  )
    .bind(hash, now)
    .first();
  if (!taken) {
    await env.DB.prepare("INSERT INTO pair_fails (at) VALUES (?)").bind(now).run();
    throw wrong;
  }

  const account = await env.DB.prepare("SELECT id, email FROM accounts WHERE id = ?")
    .bind(taken.account_id)
    .first();
  if (!account) throw wrong;
  const deviceId = crypto.randomUUID();
  const secret = token();
  await env.DB.prepare(
    "INSERT INTO devices (id, account_id, name, kind, model, token_hash, created, last_seen) VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
  )
    .bind(deviceId, account.id, name, kind, model, await sha256(secret), now, now)
    .run();
  return json({ token: secret, account_id: account.id, device_id: deviceId, email: account.email });
}

async function listDevices(s: Session, env: Env): Promise<Response> {
  const { results } = await env.DB.prepare(
    "SELECT id, name, kind, model, created, last_seen FROM devices WHERE account_id = ? ORDER BY created",
  )
    .bind(s.account_id)
    .all();
  return json({
    current: s.device_id,
    devices: results.map((d: any) => ({
      id: d.id,
      name: d.name,
      kind: d.kind,
      model: d.model,
      created: d.created,
      last_seen: d.last_seen,
    })),
  });
}

async function removeDevice(s: Session, env: Env, id: string): Promise<Response> {
  const done = await env.DB.prepare("DELETE FROM devices WHERE id = ? AND account_id = ?")
    .bind(id, s.account_id)
    .run();
  if (!done.meta.changes) throw new Fail(404, "no such device");
  // Close the device's live connection. A hub failure never fails the removal.
  try {
    await hub(env, s.account_id).fetch(
      new Request("https://connect/drop", { method: "POST", body: JSON.stringify({ device_id: id }) }),
    );
  } catch (e) {
    console.error("telling the hub about a removed device failed:", e);
  }
  return json({ ok: true });
}

const hub = (env: Env, accountId: string) => env.CONNECT.get(env.CONNECT.idFromName(accountId));

// GET /v1/connect  (signed in, WebSocket)  ->  the account's Tonearm Connect hub
async function connect(s: Session, env: Env, req: Request): Promise<Response> {
  if (req.headers.get("upgrade")?.toLowerCase() !== "websocket") throw new Fail(426, "WebSocket only");
  const row = await env.DB.prepare("SELECT name, kind, model FROM devices WHERE id = ?").bind(s.device_id).first();
  if (!row) throw new Fail(401, "this device is signed out");
  // A fresh set of headers: the device's details come from its row, never from the client.
  const headers = new Headers();
  for (const name of ["upgrade", "connection", "sec-websocket-key", "sec-websocket-version", "sec-websocket-protocol", "sec-websocket-extensions"]) {
    const value = req.headers.get(name);
    if (value) headers.set(name, value);
  }
  // Encoded, since a header can't carry every character a name can.
  headers.set("x-device-id", s.device_id);
  headers.set("x-account-id", s.account_id);
  headers.set("x-device-name", encodeURIComponent(row.name ?? ""));
  headers.set("x-device-kind", encodeURIComponent(row.kind ?? ""));
  headers.set("x-device-model", encodeURIComponent(row.model ?? ""));
  return hub(env, s.account_id).fetch(new Request("https://connect/live", { method: "GET", headers }));
}

// GET /v1/settings?since=<ms>  ->  changed entries (deleted ones have value null)
async function readSettings(s: Session, env: Env, url: URL): Promise<Response> {
  const since = Number(url.searchParams.get("since") ?? 0) || 0;
  const { results } = await env.DB.prepare(
    "SELECT key, value, updated FROM settings WHERE account_id = ? AND updated > ? ORDER BY updated",
  )
    .bind(s.account_id, since)
    .all();
  return json({ now: Date.now(), settings: results });
}

// PUT /v1/settings {changes: [{key, value|null, updated}]}  -> the stored state
// of each key sent. A change applies only if it is newer than what's stored.
async function writeSettings(s: Session, env: Env, req: Request): Promise<Response> {
  const input = await body(req);
  const changes = Array.isArray(input.changes) ? input.changes : [];
  if (changes.length > MAX_CHANGES) throw new Fail(413, "too many changes at once");
  const now = Date.now();

  // Deleted keys stay as null rows (so other devices hear of the delete);
  // only those with a value count towards the limit.
  const known = await env.DB.prepare(
    "SELECT COUNT(*) AS n FROM settings WHERE account_id = ? AND value IS NOT NULL",
  )
    .bind(s.account_id)
    .first();
  let room = MAX_KEYS - known.n;

  const writes = [];
  const keys: string[] = [];
  for (const change of changes) {
    const key = String(change?.key ?? "");
    if (!key || key.length > MAX_KEY) throw new Fail(400, "bad key");
    const value = change.value === null || change.value === undefined ? null : String(change.value);
    if (value !== null && value.length > MAX_VALUE) throw new Fail(413, "value too large");
    const updated = Math.min(Number(change.updated) || now, now + 5 * 60_000);
    if (value !== null && room-- <= 0) throw new Fail(413, "too many settings");
    keys.push(key);
    writes.push(
      env.DB.prepare(
        `INSERT INTO settings (account_id, key, value, updated, device_id) VALUES (?, ?, ?, ?, ?)
         ON CONFLICT(account_id, key) DO UPDATE SET value = excluded.value,
           updated = excluded.updated, device_id = excluded.device_id
         WHERE excluded.updated > settings.updated`,
      ).bind(s.account_id, key, value, updated, s.device_id),
    );
  }
  if (writes.length) {
    await env.DB.batch(writes);
    await nudgeSettings(env, s);
  }

  const stored = [];
  for (const key of new Set(keys)) {
    const row = await env.DB.prepare(
      "SELECT key, value, updated FROM settings WHERE account_id = ? AND key = ?",
    )
      .bind(s.account_id, key)
      .first();
    if (row) stored.push(row);
  }
  return json({ now, settings: stored });
}

// Song analyses, shared by the whole community (docs/community-analysis.md):
// one per song for every user, so each song is only ever worked out once.
// The analysis is in R2 at analysis/<video id>.json; community_analyses
// keeps its analyzer version and who sent it.
const MAX_ANALYSIS = 2 * 1024 * 1024; // one song's, as JSON: a long mix's waveform runs past 1 MB
const MAX_ANALYSIS_IDS = 50; // asked for at once
// The analyzer an analysis has to come from to be shared: the computer
// app's, with the neural network for bar starts (core analysis_share).
const SHARED_ANALYZER = 4;
// New songs (or newer versions of songs) one account may add in a UTC day.
const ANALYSES_PER_DAY = 1000;

const cleanVideoId = (value: unknown): string => {
  const id = String(value ?? "");
  if (!/^[A-Za-z0-9_-]{6,20}$/.test(id)) throw new Fail(400, "bad video id");
  return id;
};

const analysisKey = (videoId: string) => `analysis/${videoId}.json`;

const ascending = (list: unknown, max: number): boolean =>
  Array.isArray(list) &&
  list.every((x, i) => typeof x === "number" && Number.isFinite(x) && x >= 0 && x <= max && (i === 0 || x >= list[i - 1]));

/** Why an analysis doesn't make sense, or null when it does. */
function badAnalysis(data: string): string | null {
  let a: any;
  try {
    a = JSON.parse(data);
  } catch {
    return "not JSON";
  }
  if (!a || typeof a !== "object") return "not an analysis";
  const length = Number(a.length);
  if (!(length > 5 && length < 4 * 60 * 60)) return "odd length";
  const bpm = Number(a.bpm);
  if (!(bpm >= 50 && bpm <= 220)) return "tempo out of range";
  if (!ascending(a.beats, length + 1) || a.beats.length < 8) return "beats out of order";
  if (a.downbeats != null && !ascending(a.downbeats, length + 1)) return "bars out of order";
  if (a.waveform != null && (typeof a.waveform !== "string" || !/^[0-9a-f]*$/.test(a.waveform))) return "odd waveform";
  return null;
}

/** Puts an analysis in the community's, unless one as new is there. */
async function keepAnalysis(env: Env, videoId: string, version: number, data: string, account: string | null, now: number) {
  await env.CLIPS.put(analysisKey(videoId), data, { httpMetadata: { contentType: "application/json" } });
  await env.DB.prepare(
    `INSERT INTO community_analyses (video_id, version, account_id, updated, size) VALUES (?, ?, ?, ?, ?)
     ON CONFLICT(video_id) DO UPDATE SET version = excluded.version, account_id = excluded.account_id,
       updated = excluded.updated, size = excluded.size
     WHERE excluded.version > community_analyses.version`,
  )
    .bind(videoId, version, account, now, data.length)
    .run();
}

// PUT /v1/analysis/<video id> {version, data}  ->  {kept, reason?}
// Into the community's: the first one of a song is kept, and only an
// analysis from a newer analyzer replaces it. One that isn't kept answers
// 200 all the same, so an app sharing its backlog carries on past it.
async function writeAnalysis(s: Session, env: Env, req: Request, videoId: string): Promise<Response> {
  // Sent as a JSON string inside JSON, so a little over the analysis itself.
  const input = await body(req, MAX_ANALYSIS + 64 * 1024);
  const version = Math.floor(Number(input.version));
  if (!(version > 0 && version < 1000)) throw new Fail(400, "bad version");
  const data = typeof input.data === "string" ? input.data : JSON.stringify(input.data ?? null);
  if (data.length > MAX_ANALYSIS) throw new Fail(413, "analysis too large");
  await keepSongNames(env, [{ video_id: videoId, title: input.title, artist: input.artist }]);
  if (version < SHARED_ANALYZER) return json({ kept: false, reason: "only the computer app's analyses are shared" });
  const there: any = await env.DB.prepare("SELECT version FROM community_analyses WHERE video_id = ?").bind(videoId).first();
  if (there && there.version >= version) return json({ kept: false, reason: "already shared" });
  const bad = badAnalysis(data);
  if (bad) return json({ kept: false, reason: bad });
  const now = Date.now();
  const day = new Date(now).toISOString().slice(0, 10);
  const today: any = await env.DB.prepare("SELECT n FROM analysis_uploads WHERE account_id = ? AND day = ?")
    .bind(s.account_id, day)
    .first();
  if ((today?.n ?? 0) >= ANALYSES_PER_DAY) throw new Fail(429, "that's enough songs for today");
  await keepAnalysis(env, videoId, version, data, s.account_id, now);
  await keepSongNames(env, [{ video_id: videoId, title: input.title, artist: input.artist }]);
  await env.DB.prepare(
    "INSERT INTO analysis_uploads (account_id, day, n) VALUES (?, ?, 1) ON CONFLICT (account_id, day) DO UPDATE SET n = n + 1",
  )
    .bind(s.account_id, day)
    .run();
  return json({ kept: true });
}

/** Tells the account's devices that synced settings changed, so they
 *  sync now rather than at their next turn. The writer skips its own. */
async function nudgeSettings(env: Env, s: Session): Promise<void> {
  try {
    await hub(env, s.account_id).fetch(
      new Request("https://connect/push", {
        method: "POST",
        body: JSON.stringify({ type: "settings", from: s.device_id }),
      }),
    );
  } catch {}
}

// GET /v1/analysis?ids=a,b,c  ->  {analyses: {<id>: {version, data}}, unnamed, mixes: [{from, to, settings}]}, only those kept
// A song the community hasn't got yet, but one account shared before
// sharing was the community's (the analyses table), is brought over the
// first time it's asked for.
async function readAnalyses(s: Session, env: Env, url: URL): Promise<Response> {
  const ids = [...new Set((url.searchParams.get("ids") ?? "").split(",").filter(Boolean))];
  if (ids.length > MAX_ANALYSIS_IDS) throw new Fail(413, "too many songs at once");
  ids.forEach(cleanVideoId);
  const analyses: Record<string, { version: number; data: string }> = {};
  if (!ids.length) return json({ analyses });
  const marks = ids.map(() => "?").join(",");
  const { results } = await env.DB.prepare(`SELECT video_id, version FROM community_analyses WHERE video_id IN (${marks})`)
    .bind(...ids)
    .all();
  const found = new Map<string, number>((results as any[]).map((row) => [row.video_id, row.version]));
  await Promise.all(
    [...found].map(async ([id, version]) => {
      const object = await env.CLIPS.get(analysisKey(id));
      if (object) analyses[id] = { version, data: await object.text() };
    }),
  );
  const missing = ids.filter((id) => !found.has(id));
  if (missing.length) {
    const { results: old } = await env.DB.prepare(
      `SELECT video_id, version, data, account_id FROM analyses
       WHERE video_id IN (${missing.map(() => "?").join(",")}) AND version >= ?
       ORDER BY version DESC, updated ASC`,
    )
      .bind(...missing, SHARED_ANALYZER)
      .all();
    const now = Date.now();
    for (const row of old as any[]) {
      if (analyses[row.video_id] || badAnalysis(row.data)) continue;
      await keepAnalysis(env, row.video_id, row.version, row.data, row.account_id, now);
      analyses[row.video_id] = { version: row.version, data: row.data };
    }
  }
  // Songs the dashboard has no name for, which the app names from its
  // signed-in YouTube Music (writeSongNames): YouTube's public lookup
  // can't name every song.
  const sent = Object.keys(analyses);
  let unnamed: string[] = [];
  if (sent.length) {
    const { results: named } = await env.DB.prepare(
      `SELECT video_id FROM admin_songs WHERE video_id IN (${sent.map(() => "?").join(",")}) AND title IS NOT NULL`,
    )
      .bind(...sent)
      .all();
    const have = new Set((named as any[]).map((r) => r.video_id));
    unnamed = sent.filter((id) => !have.has(id));
  }
  // Mixes the correction library has from these songs, played where the
  // listener saved none of their own.
  const mixes = await mixLibrary.forSongs(env, ids);
  return json({ analyses, unnamed, mixes });
}

const MAX_NAME = 300;
const MAX_NAMES = 50; // sent at once

/**
 * Keeps songs' names from an app, for the dashboard, where it has none yet:
 * only for songs in the community's analyses, and never over a name found.
 */
async function keepSongNames(env: Env, names: { video_id: string; title: unknown; artist: unknown }[]) {
  const now = Date.now();
  const writes = names.flatMap((n) => {
    const title = typeof n.title === "string" ? n.title.trim().slice(0, MAX_NAME) : "";
    if (!title) return [];
    const artist = typeof n.artist === "string" ? n.artist.trim().slice(0, MAX_NAME) : "";
    return [
      env.DB.prepare(
        `INSERT INTO admin_songs (video_id, title, artist, named)
         SELECT ?, ?, ?, ? WHERE EXISTS (SELECT 1 FROM community_analyses WHERE video_id = ?)
         ON CONFLICT(video_id) DO UPDATE SET title = excluded.title, artist = excluded.artist, named = excluded.named
         WHERE admin_songs.title IS NULL`,
      ).bind(n.video_id, title, artist, now, n.video_id),
    ];
  });
  if (writes.length) await env.DB.batch(writes);
}

// POST /v1/analysis-names {names: [{video_id, title, artist}]}  ->  {}
// Names for the songs readAnalyses said it had none for.
async function writeSongNames(env: Env, req: Request): Promise<Response> {
  const input = await body(req, 64 * 1024);
  const names = Array.isArray(input.names) ? input.names.slice(0, MAX_NAMES) : [];
  await keepSongNames(
    env,
    names.map((n: any) => ({ video_id: cleanVideoId(n?.video_id), title: n?.title, artist: n?.artist })),
  );
  return json({});
}

const MAX_DJ = 512 * 1024; // the day's mixes, as JSON

// GET /v1/dj  ->  {day, data}, or {} before any device made them
async function readDj(s: Session, env: Env): Promise<Response> {
  const row = await env.DB.prepare("SELECT day, data FROM dj_mixes WHERE account_id = ?")
    .bind(s.account_id)
    .first();
  return json(row ? { day: row.day, data: row.data } : {});
}

// PUT /v1/dj {day, data}  ->  {day, data}: the mixes kept for that day.
// The first device to send a day's mixes wins; one sending the same day
// later gets those back instead, so all devices show the same mixes.
async function writeDj(s: Session, env: Env, req: Request): Promise<Response> {
  const input = await body(req);
  const day = String(input.day ?? "");
  if (!/^\d{4}-\d{2}-\d{2}$/.test(day)) throw new Fail(400, "bad day");
  const data = typeof input.data === "string" ? input.data : JSON.stringify(input.data ?? null);
  if (data.length > MAX_DJ) throw new Fail(413, "mixes too large");
  // Mixes with covers (Tonearm Mixes) replace the same day's
  // mood mixes of an older Tonearm, which newer ones can't read; mixes made
  // again on purpose replace the day's for every device.
  const old = await env.DB.prepare("SELECT day, data, remade_day, remakes FROM dj_mixes WHERE account_id = ?")
    .bind(s.account_id)
    .first<{ day: string; data: string; remade_day: string | null; remakes: number }>();
  // Made again a few times a day at most; past that, the day's stay.
  const remade = old?.remade_day === day ? old.remakes : 0;
  const remake = input.remake === true && old?.day === day && remade < DJ_REMAKES_PER_DAY;
  const replace = old?.day === day && hasLooks(data) && (remake || !hasLooks(old.data));
  await env.DB.prepare(
    `INSERT INTO dj_mixes (account_id, day, data, updated) VALUES (?, ?, ?, ?)
     ON CONFLICT(account_id) DO UPDATE SET day = excluded.day, data = excluded.data,
       updated = excluded.updated, remade_day = ?, remakes = ?
     WHERE excluded.day > dj_mixes.day OR ?`,
  )
    .bind(s.account_id, day, data, Date.now(), day, remake && replace ? remade + 1 : remade, replace ? 1 : 0)
    .run();
  return readDj(s, env);
}

/** Whether a day's mixes have covers: the first mix has a look. */
function hasLooks(data: string): boolean {
  try {
    const mixes = JSON.parse(data)?.mixes;
    return Array.isArray(mixes) && mixes.length > 0 && typeof mixes[0]?.look === "object" && mixes[0].look !== null;
  } catch {
    return false;
  }
}

const PARTY_FAILS_PER_MINUTE = 3000; // lookups of codes that don't exist, across everyone, as for pairing

const room = (env: Env, code: string) => env.PARTY.get(env.PARTY.idFromName(code));

/** Asks a Party's room, passing the request's body and sign-in along. */
function ask(env: Env, code: string, op: string, req: Request, body?: unknown): Promise<Response> {
  const headers = new Headers();
  for (const name of ["authorization", "upgrade", "connection", "sec-websocket-key", "sec-websocket-version", "sec-websocket-protocol", "sec-websocket-extensions"]) {
    const value = req.headers.get(name);
    if (value) headers.set(name, value);
  }
  const url = new URL(req.url);
  const target = `https://party${op}${url.search}`;
  return room(env, code).fetch(
    new Request(target, {
      method: body === undefined ? req.method : "POST",
      headers,
      body: body === undefined ? undefined : JSON.stringify(body),
    }),
  );
}

/** Lets the landing page show a Party to someone without the app. */
function shared(response: Response): Response {
  const out = new Response(response.body, response);
  out.headers.set("access-control-allow-origin", "*");
  return out;
}

// POST /v1/party {name?, host_name?}  (signed in)  ->  {code, name, link, token, member_id}
async function startParty(s: Session, env: Env, req: Request): Promise<Response> {
  const input = await body(req);
  for (let tries = 0; tries < 5; tries++) {
    const code = partyCode();
    const made = await room(env, code).fetch(
      new Request("https://party/create", {
        method: "POST",
        body: JSON.stringify({ code, name: input.name, host_name: input.host_name, account_id: s.account_id }),
      }),
    );
    if (made.status === 409) continue;
    const answer: any = await made.json();
    // Friends see it and can ask to join. Never fails the start.
    try {
      await friends.partyStarted(env, s.account_id, answer.code, answer.name);
    } catch (e) {
      console.error("telling friends about a Party failed:", e);
    }
    return json({ ...answer, link: `${env.PARTY_LINK}${code}` });
  }
  throw new Fail(503, "couldn't find a free Party code; try again");
}

/** Counts lookups of codes that don't exist, so codes can't be guessed quickly. */
async function partyMiss(env: Env, response: Response): Promise<Response> {
  if (response.status === 404) {
    await env.DB.prepare("INSERT INTO party_fails (at) VALUES (?)").bind(Date.now()).run();
  }
  return response;
}

async function partyRoute(req: Request, env: Env, path: string): Promise<Response | null> {
  const method = req.method;
  if (path === "/v1/party" && method === "POST") return startParty(await session(req, env), env, req);
  const match = path.match(/^\/v1\/party\/([^/]+)(\/join|\/live)?$/);
  if (!match) return null;
  const code = cleanPartyCode(decodeURIComponent(match[1]));
  const op = match[2] ?? "";
  if (!code) throw new Fail(404, "no such Party, or it has ended");

  if (method === "OPTIONS") {
    return new Response(null, {
      status: 204,
      // GET to look, POST (with a JSON body) to join from the Party page.
      headers: {
        "access-control-allow-origin": "*",
        "access-control-allow-methods": "GET, POST",
        "access-control-allow-headers": "content-type",
        "access-control-max-age": "86400",
      },
    });
  }
  // Guessing: lookups and joins of codes that don't exist are limited.
  if ((op === "" && method === "GET") || op === "/join") {
    await tryCode(req, env.PARTY_TRIES);
    const now = Date.now();
    await env.DB.prepare("DELETE FROM party_fails WHERE at < ?").bind(now - 60_000).run();
    const fails = await env.DB.prepare("SELECT COUNT(*) AS n FROM party_fails").first();
    if (fails.n >= PARTY_FAILS_PER_MINUTE) throw new Fail(429, "too many wrong codes; wait a minute");
  }
  if (op === "" && method === "GET") return shared(await partyMiss(env, await ask(env, code, "/summary", req)));
  if (op === "/join" && method === "POST") {
    const input = await body(req);
    return shared(await partyMiss(env, await ask(env, code, "/join", req, { name: input.name })));
  }
  if (op === "/live" && method === "GET") {
    // A refusal is for the guest page to read, which is on another host.
    const live = await ask(env, code, "/live", req);
    return live.status === 101 ? live : shared(live);
  }
  if (op === "" && method === "DELETE") return ask(env, code, "/end", req);
  return null;
}

async function route(req: Request, env: Env): Promise<Response> {
  const url = new URL(req.url);
  const path = url.pathname.replace(/\/+$/, "") || "/";
  const method = req.method;

  if (path === "/v1/config" && method === "GET") {
    return json({ host: env.BASE_HOST, api: "v1" });
  }
  if (path.startsWith("/v1/models/") && method === "GET") {
    const answer = await voiceMaps.model(env, path);
    if (answer) return answer;
  }
  // The logo, for the tab of the pages served here (the assistant sign-in).
  if (path === "/favicon.svg" || path === "/favicon.ico") return admin.siteFile("/logo.svg", "image/svg+xml");
  // AI assistants through the cloud: /mcp and its OAuth sign-in.
  if (path === "/mcp" || path.startsWith("/oauth/") || path.startsWith("/.well-known/oauth-")) {
    const answer = await assistants.route(req, env, path, {
      sendCode: (email) => sendSignInCode(env, email),
      checkCode: (email, code) => checkSignInCode(env, email, code),
      cleanEmail,
      sha256,
      token,
    });
    if (answer) return answer;
  }
  if (path === "/v1/auth/code" && method === "POST") return requestCode(req, env);
  if (path === "/v1/auth/verify" && method === "POST") return verifyCode(req, env);
  if (path === "/v1/pair/claim" && method === "POST") return claimPairing(req, env);
  // Discord sends the browser here after its sign-in; it carries no Tonearm sign-in.
  if (path === "/v1/discord/callback" && method === "GET") return discord.finishLink(env, url);
  if (path === "/v1/party" || path.startsWith("/v1/party/")) {
    const answer = await partyRoute(req, env, path);
    if (answer) return answer;
  }
  // Open, though a signed-in lookup also says how the two stand.
  if (path.startsWith("/v1/pictures/") || path.startsWith("/v1/users/")) {
    const s = req.headers.get("authorization") ? await session(req, env).catch(() => null) : null;
    const answer = await friends.openRoute(req, env, path, s);
    if (answer) return answer;
  }

  if (path.startsWith("/v1/transitions/")) {
    const answer = await transitions.openRoute(req, env, path, `https://${env.BASE_HOST}`);
    if (answer) return answer;
  }

  if (path.startsWith("/v1/")) {
    const s = await session(req, env);
    // Anything but a read counts towards the account's saves a minute.
    if (method !== "GET" && env.WRITES && !(await env.WRITES.limit({ key: s.account_id })).success) {
      throw new Fail(429, "too many changes; wait a minute");
    }
    const answer = (await friends.route(req, env, path, s)) ?? (await transitions.route(req, env, path, s, env.TRANSITION_LINK)) ?? (await listening.route(req, env, url, s.account_id)) ?? (await voiceMaps.route(req, env, url, s.account_id));
    if (answer) return answer;
    if (path === "/v1/me" && method === "GET") {
      const developer = await mixReports.isDeveloper(env, s.account_id);
      return json({ account_id: s.account_id, device_id: s.device_id, email: s.email, developer });
    }
    if (path === "/v1/mix-reports" && method === "POST") return mixReports.report(s, env, await body(req), clientOf(req));
    if (path === "/v1/mix-reports" && method === "GET") return mixReports.list(s, env);
    if (path === "/v1/mix-reports/settle" && method === "POST") return mixReports.settleFromApp(s, env, await body(req));
    if (path === "/v1/mix-reports/corrections" && method === "GET") return mixReports.corrections(s, env);
    if (path === "/v1/mix-library" && method === "PUT") return mixLibrary.share(s, env, await body(req));
    if (path === "/v1/mix-library" && method === "DELETE") return mixLibrary.unshare(s, env, await body(req));
    if (path === "/v1/mix-library" && method === "GET") return mixLibrary.list(s, env);
    if (path === "/v1/mix-library/for" && method === "GET") return mixLibrary.forRequest(env, url);
    if (path === "/v1/mix-lessons" && method === "POST") return mixLessons.keep(s, env, await body(req), clientOf(req));
    if (path === "/v1/mix-lessons" && method === "GET") return mixLessons.list(s, env, url);
    if (path === "/v1/mix-counts" && method === "POST") return mixReports.count(s, env, await body(req), clientOf(req));
    if (path === "/v1/auth/logout" && method === "POST") return removeDevice(s, env, s.device_id);
    if (path === "/v1/pair/start" && method === "POST") return startPairing(s, env);
    if (path === "/v1/devices" && method === "GET") return listDevices(s, env);
    if (path.startsWith("/v1/devices/") && method === "DELETE") {
      return removeDevice(s, env, path.slice("/v1/devices/".length));
    }
    if (path === "/v1/connect" && method === "GET") return connect(s, env, req);
    if (path === "/v1/assistants" && method === "GET") return assistants.list(env, s.account_id);
    if (path.startsWith("/v1/assistants/") && method === "DELETE") {
      return assistants.disconnect(env, s.account_id, decodeURIComponent(path.slice("/v1/assistants/".length)));
    }
    if (path === "/v1/settings" && method === "GET") return readSettings(s, env, url);
    if (path === "/v1/settings" && method === "PUT") return writeSettings(s, env, req);
    if (path === "/v1/analysis" && method === "GET") return readAnalyses(s, env, url);
    if (path === "/v1/analysis-names" && method === "POST") return writeSongNames(env, req);
    if (path.startsWith("/v1/analysis/") && method === "PUT") {
      return writeAnalysis(s, env, req, cleanVideoId(decodeURIComponent(path.slice("/v1/analysis/".length))));
    }
    // Before a Tonearm DJ set starts.
    if (path === "/v1/live-dj" && method === "GET") return json({ allowed: await liveDj.allowed(env, s.account_id) });
    if (path === "/v1/dj" && method === "GET") return readDj(s, env);
    if (path === "/v1/dj" && method === "PUT") return writeDj(s, env, req);
    if (path === "/v1/discord" && method === "GET") return discord.linkStatus(s, env);
    if (path === "/v1/discord" && method === "DELETE") return discord.unlink(s, env);
    if (path === "/v1/discord/link" && method === "POST") return discord.startLink(s, env, url);
    if (path === "/v1/discord/presence" && method === "PUT") return discord.setPresence(s, env, await body(req));
  }
  throw new Fail(404, "not found");
}

/** The daily cron in wrangler.jsonc; the other one is hourly. */
const DAILY_CRON = "17 4 * * *";

export default {
  async fetch(req: Request, env: Env, ctx: { waitUntil(p: Promise<unknown>): void }): Promise<Response> {
    // The admin dashboard has an address of its own.
    if (new URL(req.url).hostname === env.ADMIN_HOST) {
      try {
        return await admin.handle(req, env);
      } catch (e) {
        console.error("admin:", e);
        return new Response("Something went wrong.", { status: 500 });
      }
    }
    try {
      return await route(req, env);
    } catch (e) {
      if (e instanceof Fail) {
        if (e.status === 429) ctx.waitUntil(admin.logEvent(env, "limit", req, 429, e.message));
        const failed = json({ error: e.message }, e.status);
        // The Party page joins from the browser: it reads why it couldn't.
        return new URL(req.url).pathname.startsWith("/v1/party/") ? shared(failed) : failed;
      }
      console.error("unhandled:", e);
      ctx.waitUntil(admin.logEvent(env, "error", req, 500, String((e as any)?.stack ?? e)));
      return json({ error: "something went wrong" }, 500);
    }
  },

  // The crons (wrangler.jsonc): hourly, names for the dashboard's songs;
  // daily, shared transitions past their 30 days and the dashboard's day.
  async scheduled(event: { cron: string }, env: Env): Promise<void> {
    await admin.nameSongs(env);
    if (event.cron !== DAILY_CRON) return;
    const gone = await transitions.sweep(env);
    if (gone) console.log(`deleted ${gone} expired shared transitions`);
    await admin.daily(env);
    await mixReports.sweep(env);
  },
};
