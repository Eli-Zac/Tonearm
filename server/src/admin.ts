// The admin dashboard at ADMIN_HOST: how many people use Tonearm, on what,
// what's happening right now, and how the server is doing. Signed in with
// GitHub, and only the accounts in ADMIN_GITHUB_IDS get in. Read-only but
// for two things: an account's Developer switch and settling mix reports.
//
// Never shows listening history or anything from YouTube Music, Spotify or
// Last.fm: an account's page holds its email, devices and counts alone.
//
// The page (admin-page.ts) is one document for every address below; its
// script draws the page the address names and fetches its numbers from /api/*.
import { PAGE, SIGN_IN_PAGE, NOT_ALLOWED_PAGE } from "./admin-page";
import * as liveDj from "./live-dj";
import * as mixReports from "./mix-reports";

export interface AdminEnv {
  DB: any;
  PARTY: any;
  CONNECT: any;
  CLIPS: any; // R2: analysis/<video id>.json and <transition id>.mp3
  ADMIN_HOST: string;
  ADMIN_GITHUB_IDS: string; // comma-separated GitHub user ids
  GITHUB_CLIENT_ID?: string;
  GITHUB_CLIENT_SECRET?: string; // secret
  LIVE_DJ_OPEN?: string;
  CF_ACCOUNT_ID: string;
  CF_API_TOKEN?: string; // secret: Account Analytics read, for request counts
}

const DAY_MS = 24 * 60 * 60 * 1000;
const SESSION_MS = 30 * DAY_MS;
const STATE_MS = 10 * 60_000;
const EVENTS_KEPT_MS = 30 * DAY_MS;
// The most hubs and Parties asked how they are at once, so one look stays quick.
const LIVE_HUBS = 300;
const LIVE_PARTIES = 50;
const PER_PAGE = 50;
const SCRIPT = "tonearm-server";
const SITE = "https://tonearm.eli-zac.dev";
// The dashboard's own addresses; anything else is its "not found" page.
const PAGES = /^\/(accounts(\/[^/]+)?|devices|songs|transitions|dj|reports|verified|parties|health|storage|features)?$/;

const SECURITY = {
  "content-security-policy":
    "default-src 'self'; script-src 'self' 'unsafe-inline'; style-src 'self' 'unsafe-inline'; img-src 'self' data: https://i.ytimg.com; frame-ancestors 'none'",
  "x-frame-options": "DENY",
  "referrer-policy": "no-referrer",
  "cache-control": "no-store",
};

const page = (html: string, status = 200, extra: Record<string, string> = {}) =>
  new Response(html, { status, headers: { "content-type": "text/html; charset=utf-8", ...SECURITY, ...extra } });

const data = (body: unknown, status = 200) =>
  new Response(JSON.stringify(body), { status, headers: { "content-type": "application/json", ...SECURITY } });

const redirect = (to: string, cookies: string[] = []) => {
  const headers = new Headers({ location: to, ...SECURITY });
  for (const c of cookies) headers.append("set-cookie", c);
  return new Response(null, { status: 302, headers });
};

async function sha256(text: string): Promise<string> {
  const hash = new Uint8Array(await crypto.subtle.digest("SHA-256", new TextEncoder().encode(text)));
  return [...hash].map((b) => b.toString(16).padStart(2, "0")).join("");
}

function randomToken(): string {
  const bytes = crypto.getRandomValues(new Uint8Array(32));
  return btoa(String.fromCharCode(...bytes)).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
}

function cookie(req: Request, name: string): string {
  for (const part of (req.headers.get("cookie") ?? "").split(";")) {
    const [key, ...rest] = part.trim().split("=");
    if (key === name) return rest.join("=");
  }
  return "";
}

const setCookie = (name: string, value: string, maxAgeS: number) =>
  `${name}=${value}; Path=/; Max-Age=${maxAgeS}; HttpOnly; Secure; SameSite=Lax`;

const allowed = (env: AdminEnv, id: number) =>
  env.ADMIN_GITHUB_IDS.split(",").map((s) => s.trim()).filter(Boolean).includes(String(id));

/** A page of the dashboard to come back to after signing in, or "/" if it isn't one. */
function backTo(to: string | null): string {
  if (!to || !to.startsWith("/") || to.startsWith("//") || /[\s\\]/.test(to) || to.length > 300) return "/";
  return PAGES.test(new URL(to, "https://x").pathname.replace(/\/+$/, "") || "/") ? to : "/";
}

/** Who is signed in to the dashboard in this browser, or null. */
async function admin(req: Request, env: AdminEnv): Promise<{ login: string; githubId: number } | null> {
  const given = cookie(req, "admin");
  if (!given) return null;
  const row = await env.DB.prepare("SELECT github_id, login, expires FROM admin_sessions WHERE token_hash = ?")
    .bind(await sha256(given))
    .first();
  if (!row || row.expires < Date.now() || !allowed(env, row.github_id)) return null;
  return { login: row.login, githubId: Number(row.github_id) };
}

// GitHub's sign-in, step 1: off to GitHub, with a state only this browser
// holds, and the page to come back to.
function startSignIn(env: AdminEnv, url: URL): Response {
  if (!env.GITHUB_CLIENT_ID || !env.GITHUB_CLIENT_SECRET) return page(SIGN_IN_PAGE("GitHub sign-in isn't set up on the server yet.", "/"), 503);
  const state = randomToken();
  const to = new URL("https://github.com/login/oauth/authorize");
  to.searchParams.set("client_id", env.GITHUB_CLIENT_ID);
  to.searchParams.set("redirect_uri", `https://${env.ADMIN_HOST}/callback`);
  to.searchParams.set("state", state);
  to.searchParams.set("allow_signup", "false");
  return redirect(to.toString(), [
    setCookie("admin_state", state, STATE_MS / 1000),
    setCookie("admin_to", encodeURIComponent(backTo(url.searchParams.get("to"))), STATE_MS / 1000),
  ]);
}

// Step 2: GitHub sends the browser back with a code. Its token is used once
// to learn who this is, and never kept.
async function finishSignIn(req: Request, env: AdminEnv, url: URL): Promise<Response> {
  const state = url.searchParams.get("state") ?? "";
  const expected = cookie(req, "admin_state");
  let to = "/";
  try {
    to = backTo(decodeURIComponent(cookie(req, "admin_to")));
  } catch {}
  const clear = [setCookie("admin_state", "", 0), setCookie("admin_to", "", 0)];
  const failed = (html: string, status: number) => {
    const headers = new Headers({ "content-type": "text/html; charset=utf-8", ...SECURITY });
    for (const c of clear) headers.append("set-cookie", c);
    return new Response(html, { status, headers });
  };
  if (!state || !expected || state !== expected) return failed(SIGN_IN_PAGE("That sign-in expired. Try again.", to), 400);
  const swap = await fetch("https://github.com/login/oauth/access_token", {
    method: "POST",
    headers: { accept: "application/json", "content-type": "application/json" },
    body: JSON.stringify({
      client_id: env.GITHUB_CLIENT_ID,
      client_secret: env.GITHUB_CLIENT_SECRET,
      code: url.searchParams.get("code") ?? "",
      redirect_uri: `https://${env.ADMIN_HOST}/callback`,
    }),
  });
  const tokenAnswer: any = await swap.json().catch(() => ({}));
  if (!tokenAnswer.access_token) return failed(SIGN_IN_PAGE("GitHub didn't sign you in. Try again.", to), 400);
  const who = await fetch("https://api.github.com/user", {
    headers: { authorization: `Bearer ${tokenAnswer.access_token}`, "user-agent": "tonearm-admin", accept: "application/vnd.github+json" },
  });
  const user: any = await who.json().catch(() => ({}));
  if (!user.id || !allowed(env, user.id)) return failed(NOT_ALLOWED_PAGE(String(user.login ?? "")), 403);
  const secret = randomToken();
  const now = Date.now();
  await env.DB.batch([
    env.DB.prepare("DELETE FROM admin_sessions WHERE expires < ?").bind(now),
    env.DB.prepare("INSERT INTO admin_sessions (token_hash, github_id, login, expires) VALUES (?, ?, ?, ?)").bind(
      await sha256(secret),
      user.id,
      String(user.login ?? ""),
      now + SESSION_MS,
    ),
  ]);
  return redirect(to, [...clear, setCookie("admin", secret, SESSION_MS / 1000)]);
}

async function signOut(req: Request, env: AdminEnv): Promise<Response> {
  const given = cookie(req, "admin");
  if (given) await env.DB.prepare("DELETE FROM admin_sessions WHERE token_hash = ?").bind(await sha256(given)).run();
  return redirect("/", [setCookie("admin", "", 0)]);
}

const one = async (env: AdminEnv, sql: string, ...binds: unknown[]): Promise<number> =>
  Number((await env.DB.prepare(sql).bind(...binds).first())?.n ?? 0);

/** A whole number from the address, kept to the choices given. */
function choice(url: URL, name: string, choices: number[], fallback: number): number {
  const n = Number(url.searchParams.get(name));
  return choices.includes(n) ? n : fallback;
}

function pageOf(url: URL): number {
  const n = Math.floor(Number(url.searchParams.get("page")));
  return Number.isFinite(n) && n >= 1 ? Math.min(n, 10_000) : 1;
}

/** The UTC date `days - 1` days ago, so a range of 7 ends with today and holds 7 days. */
const firstDay = (now: number, days: number) => new Date(now - (days - 1) * DAY_MS).toISOString().slice(0, 10);
const startOfDay = (day: string) => Date.parse(`${day}T00:00:00Z`);

/** The totals as they stand now: what the dashboard shows, and what the daily snapshot keeps. */
export async function totals(env: AdminEnv, now = Date.now()) {
  const since = (days: number) => now - days * DAY_MS;
  const activeAccounts = (days: number) =>
    one(env, "SELECT COUNT(DISTINCT account_id) AS n FROM devices WHERE last_seen > ?", since(days));
  const activeDevices = (days: number) => one(env, "SELECT COUNT(*) AS n FROM devices WHERE last_seen > ?", since(days));
  const [
    accounts, accountsNew1, accountsNew7, devices,
    active1, active7, active30, devicesActive1, devicesActive7, devicesActive30,
    profiles, friendships, djMade1, analyses, analysesNew1, transitions, transitionsNew1, discord, partiesNow,
  ] = await Promise.all([
    one(env, "SELECT COUNT(*) AS n FROM accounts"),
    one(env, "SELECT COUNT(*) AS n FROM accounts WHERE created > ?", since(1)),
    one(env, "SELECT COUNT(*) AS n FROM accounts WHERE created > ?", since(7)),
    one(env, "SELECT COUNT(*) AS n FROM devices"),
    activeAccounts(1), activeAccounts(7), activeAccounts(30),
    activeDevices(1), activeDevices(7), activeDevices(30),
    one(env, "SELECT COUNT(*) AS n FROM profiles"),
    one(env, "SELECT COUNT(*) AS n FROM friends WHERE status = 'accepted'"),
    one(env, "SELECT COUNT(*) AS n FROM dj_mixes WHERE updated > ?", since(1)),
    one(env, "SELECT COUNT(*) AS n FROM community_analyses"),
    one(env, "SELECT COUNT(*) AS n FROM community_analyses WHERE updated > ?", since(1)),
    one(env, "SELECT COUNT(*) AS n FROM transitions WHERE expires > ?", now),
    one(env, "SELECT COUNT(*) AS n FROM transitions WHERE created > ?", since(1)),
    one(env, "SELECT COUNT(*) AS n FROM discord_links"),
    one(env, "SELECT COUNT(*) AS n FROM hosting"),
  ]);
  return {
    accounts, accounts_new_1d: accountsNew1, accounts_new_7d: accountsNew7, devices,
    active_accounts_1d: active1, active_accounts_7d: active7, active_accounts_30d: active30,
    active_devices_1d: devicesActive1, active_devices_7d: devicesActive7, active_devices_30d: devicesActive30,
    profiles, friendships, dj_made_1d: djMade1, analyses, analyses_new_1d: analysesNew1,
    transitions, transitions_new_1d: transitionsNew1, discord_links: discord, parties: partiesNow,
  };
}

const summary = async (env: AdminEnv) => data(await totals(env));

// The daily snapshots over a range, and new accounts a day, worked out from
// the accounts themselves so that chart doesn't wait for snapshots.
async function history(env: AdminEnv, url: URL): Promise<Response> {
  const now = Date.now();
  const days = choice(url, "days", [7, 30, 90], 30);
  const from = firstDay(now, days);
  const [snapshots, newPerDay] = await Promise.all([
    env.DB.prepare("SELECT day, data FROM daily_stats WHERE day >= ? ORDER BY day").bind(from).all(),
    env.DB.prepare(
      "SELECT strftime('%Y-%m-%d', created / 1000, 'unixepoch') AS day, COUNT(*) AS n FROM accounts WHERE created >= ? GROUP BY day ORDER BY day",
    ).bind(startOfDay(from)).all(),
  ]);
  return data({
    days,
    snapshots: (snapshots.results as any[]).map((r) => ({ day: r.day, ...JSON.parse(r.data) })),
    new_per_day: newPerDay.results,
  });
}

/** What a device runs, for the systems table: its app's word, or its kind while it hasn't said. */
const SYSTEM_OF = `CASE WHEN platform != '' THEN platform WHEN kind = 'computer' THEN 'computer (not reported)' ELSE kind || ' (not reported)' END`;

async function devices(env: AdminEnv): Promise<Response> {
  const since = Date.now() - 30 * DAY_MS;
  const [systems, versions] = await Promise.all([
    env.DB.prepare(`SELECT ${SYSTEM_OF} AS system, COUNT(*) AS n FROM devices WHERE last_seen > ? GROUP BY system ORDER BY n DESC, system`)
      .bind(since).all(),
    env.DB.prepare(
      `SELECT ${SYSTEM_OF} AS system, version, COUNT(*) AS n FROM devices WHERE last_seen > ? AND (version IS NULL OR version NOT GLOB '*[^0-9.]*') GROUP BY system, version ORDER BY system, n DESC, version DESC`,
    ).bind(since).all(),
  ]);
  return data({ systems: systems.results, versions: versions.results });
}

// Right now: each Party in progress (from Friends' hosting rows), asked for
// its listeners, and each recently seen account's hub, asked how many of its
// devices are connected.
async function live(env: AdminEnv): Promise<Response> {
  const now = Date.now();
  const { results: hosting } = await env.DB.prepare("SELECT code, name, started FROM hosting ORDER BY started DESC LIMIT ?")
    .bind(LIVE_PARTIES)
    .all();
  const parties = (
    await Promise.all(
      (hosting as any[]).map(async (h) => {
        try {
          const answer = await env.PARTY.get(env.PARTY.idFromName(h.code)).fetch(new Request("https://party/summary"));
          if (!answer.ok) return null;
          const s: any = await answer.json();
          return { name: s.name || h.name, members: Number(s.members) || 0, started: h.started };
        } catch {
          return null;
        }
      }),
    )
  ).filter(Boolean) as { name: string; members: number; started: number }[];
  const { results: recent } = await env.DB.prepare(
    "SELECT DISTINCT account_id FROM devices WHERE last_seen > ? LIMIT ?",
  ).bind(now - 2 * DAY_MS, LIVE_HUBS).all();
  let connected = 0;
  let accounts = 0;
  await Promise.all(
    (recent as any[]).map(async (r) => {
      try {
        const answer = await env.CONNECT.get(env.CONNECT.idFromName(r.account_id)).fetch(new Request("https://connect/online"));
        const n = Number(((await answer.json()) as any)?.devices) || 0;
        connected += n;
        if (n) accounts++;
      } catch {}
    }),
  );
  return data({
    parties,
    listeners: parties.reduce((sum, p) => sum + p.members, 0),
    connected_devices: connected,
    connected_accounts: accounts,
    hubs_asked: recent.length,
    hubs_capped: recent.length >= LIVE_HUBS,
  });
}

/** Cloudflare's own request and error counts for the server, a day at a time. */
async function cloudflare(env: AdminEnv, from: string): Promise<{ day: string; requests: number; errors: number }[] | string> {
  if (!env.CF_API_TOKEN) return "No Cloudflare token on the server yet (CF_API_TOKEN).";
  const query = `query($account: String!, $since: Date!, $script: String!) {
    viewer { accounts(filter: {accountTag: $account}) {
      workersInvocationsAdaptive(limit: 10000, filter: {scriptName: $script, date_geq: $since}) {
        sum { requests errors }
        dimensions { date }
      }
    } }
  }`;
  const answer = await fetch("https://api.cloudflare.com/client/v4/graphql", {
    method: "POST",
    headers: { authorization: `Bearer ${env.CF_API_TOKEN}`, "content-type": "application/json" },
    body: JSON.stringify({ query, variables: { account: env.CF_ACCOUNT_ID, since: from, script: SCRIPT } }),
  });
  const body: any = await answer.json().catch(() => null);
  if (!answer.ok || body?.errors?.length) return `Cloudflare said: ${body?.errors?.[0]?.message ?? answer.status}`;
  const byDay = new Map<string, { requests: number; errors: number }>();
  for (const row of body?.data?.viewer?.accounts?.[0]?.workersInvocationsAdaptive ?? []) {
    const day = row.dimensions.date;
    const seen = byDay.get(day) ?? { requests: 0, errors: 0 };
    seen.requests += Number(row.sum.requests) || 0;
    seen.errors += Number(row.sum.errors) || 0;
    byDay.set(day, seen);
  }
  return [...byDay].sort(([a], [b]) => a.localeCompare(b)).map(([day, v]) => ({ day, ...v }));
}

async function health(env: AdminEnv, url: URL): Promise<Response> {
  const days = choice(url, "days", [7, 30], 30);
  const from = firstDay(Date.now(), days);
  const [perDay, requests] = await Promise.all([
    env.DB.prepare(
      `SELECT strftime('%Y-%m-%d', at / 1000, 'unixepoch') AS day, kind, COUNT(*) AS n
         FROM server_events WHERE at >= ? GROUP BY day, kind ORDER BY day`,
    ).bind(startOfDay(from)).all(),
    cloudflare(env, from).catch((e) => `Couldn't ask Cloudflare: ${e}`),
  ]);
  return data({
    days,
    per_day: perDay.results,
    requests: typeof requests === "string" ? null : requests,
    requests_note: typeof requests === "string" ? requests : "",
  });
}

// The errors and limit hits kept, newest first, a page at a time.
async function events(env: AdminEnv, url: URL): Promise<Response> {
  const kind = url.searchParams.get("kind");
  const only = kind === "error" || kind === "limit" ? kind : "all";
  const per = Math.min(PER_PAGE, Math.max(1, Math.floor(Number(url.searchParams.get("per"))) || PER_PAGE));
  const at = pageOf(url);
  const [rows, counts] = await Promise.all([
    env.DB.prepare(
      "SELECT id, at, kind, path, status, message FROM server_events WHERE ? = 'all' OR kind = ? ORDER BY at DESC, id DESC LIMIT ? OFFSET ?",
    ).bind(only, only, per, (at - 1) * per).all(),
    env.DB.prepare("SELECT kind, COUNT(*) AS n FROM server_events GROUP BY kind").all(),
  ]);
  const count = { all: 0, error: 0, limit: 0 } as Record<string, number>;
  for (const c of counts.results as any[]) {
    count[c.kind] = Number(c.n) || 0;
    count.all += Number(c.n) || 0;
  }
  return data({ events: rows.results, kind: only, page: at, per, total: count[only], counts: count });
}

// Each sortable column of the accounts list, and how it's ordered. Accounts
// never seen stay at the end whichever way it runs.
const SORTS: Record<string, string> = {
  last_seen: "last_seen",
  created: "a.created",
  devices: "devices",
  email: "a.email",
};

async function accounts(env: AdminEnv, url: URL): Promise<Response> {
  const q = (url.searchParams.get("q") ?? "").trim().toLowerCase().slice(0, 100);
  const like = `%${q.replace(/[%_\\]/g, (c) => `\\${c}`)}%`;
  const sort = SORTS[url.searchParams.get("sort") ?? ""] ? (url.searchParams.get("sort") as string) : "last_seen";
  const dir = url.searchParams.get("dir") === "asc" ? "ASC" : "DESC";
  const at = pageOf(url);
  const where = "WHERE ? = '' OR a.email LIKE ? ESCAPE '\\' OR p.username LIKE ? ESCAPE '\\'";
  const [rows, total] = await Promise.all([
    env.DB.prepare(
      `SELECT a.id, a.email, a.created, p.username, p.picture_hash, COUNT(d.id) AS devices, MAX(d.last_seen) AS last_seen
         FROM accounts a
         LEFT JOIN devices d ON d.account_id = a.id
         LEFT JOIN profiles p ON p.account_id = a.id
        ${where}
        GROUP BY a.id ORDER BY ${SORTS[sort]} ${dir} NULLS LAST, a.id LIMIT ? OFFSET ?`,
    ).bind(q, like, like, PER_PAGE, (at - 1) * PER_PAGE).all(),
    one(env, `SELECT COUNT(*) AS n FROM accounts a LEFT JOIN profiles p ON p.account_id = a.id ${where}`, q, like, like),
  ]);
  return data({ accounts: rows.results, total, page: at, per: PER_PAGE, sort, dir: dir.toLowerCase() });
}

/** An account's profile picture, kept a day in the browser when asked for by its hash. */
async function picture(env: AdminEnv, id: string, url: URL): Promise<Response> {
  const row: any = await env.DB.prepare("SELECT picture, picture_type, picture_hash FROM profiles WHERE account_id = ?").bind(id).first();
  if (!row?.picture) return new Response("no picture", { status: 404 });
  const type = row.picture_type === "image/webp" ? "image/webp" : "image/jpeg";
  return new Response(new Uint8Array(row.picture), {
    headers: {
      "content-type": type,
      "cache-control": url.searchParams.get("v") === row.picture_hash ? "private, max-age=86400" : "private, no-cache",
    },
  });
}

async function account(env: AdminEnv, id: string): Promise<Response> {
  const row = await env.DB.prepare(
    "SELECT a.id, a.email, a.created, p.username, p.display_name, p.picture_hash FROM accounts a LEFT JOIN profiles p ON p.account_id = a.id WHERE a.id = ?",
  ).bind(id).first();
  if (!row) return data({ error: "no such account" }, 404);
  const [devices, friends, analyses, transitions, discord, dj, hosting] = await Promise.all([
    env.DB.prepare(
      "SELECT name, kind, model, platform, version, created, last_seen FROM devices WHERE account_id = ? ORDER BY last_seen DESC",
    ).bind(id).all(),
    one(env, "SELECT COUNT(*) AS n FROM friends WHERE (a = ? OR b = ?) AND status = 'accepted'", id, id),
    one(env, "SELECT COUNT(*) AS n FROM community_analyses WHERE account_id = ?", id),
    one(env, "SELECT COUNT(*) AS n FROM transitions WHERE account_id = ? AND expires > ?", id, Date.now()),
    one(env, "SELECT COUNT(*) AS n FROM discord_links WHERE account_id = ?", id),
    env.DB.prepare("SELECT day FROM dj_mixes WHERE account_id = ?").bind(id).first(),
    env.DB.prepare("SELECT name, started FROM hosting WHERE account_id = ?").bind(id).first(),
  ]);
  const [developer, live_dj] = await Promise.all([mixReports.isDeveloper(env, id), liveDj.allowed(env, id)]);
  return data({
    ...row,
    devices: devices.results,
    friends,
    analyses_shared: analyses,
    transitions_shared: transitions,
    discord_linked: discord > 0,
    dj_day: dj?.day ?? null,
    hosting: hosting ?? null,
    developer,
    live_dj,
  });
}

// ---- The changes the dashboard makes. Only from the dashboard's own
// page: a form or script on another site can't send the Origin it checks.
function sameSite(req: Request, env: AdminEnv): boolean {
  const origin = req.headers.get("origin");
  try {
    return !!origin && new URL(origin).host === req.headers.get("host");
  } catch {
    return false;
  }
}

/** An account's Developer or Tonearm DJ switch. */
async function setSwitch(req: Request, env: AdminEnv, id: string, which: string, login: string): Promise<Response> {
  let input: any = null;
  try { input = await req.json(); } catch {}
  if (typeof input?.on !== "boolean") return data({ error: "send {on}" }, 400);
  if (!(await env.DB.prepare("SELECT 1 FROM accounts WHERE id = ?").bind(id).first())) return data({ error: "no such account" }, 404);
  if (which === "live-dj") {
    await liveDj.setAllowed(env, id, input.on, login);
  } else if (input.on) {
    await env.DB.prepare("INSERT OR IGNORE INTO developers (account_id, added, added_by) VALUES (?, ?, ?)").bind(id, Date.now(), login).run();
  } else {
    await env.DB.prepare("DELETE FROM developers WHERE account_id = ?").bind(id).run();
  }
  return data({ on: input.on });
}

async function settleReports(req: Request, env: AdminEnv): Promise<Response> {
  let input: any = null;
  try { input = await req.json(); } catch {}
  const ok = (v: unknown) => /^[A-Za-z0-9_-]{6,20}$/.test(String(v ?? ""));
  if (!ok(input?.from) || !ok(input?.to) || !["resolved", "dismissed"].includes(input?.status)) return data({ error: "bad request" }, 400);
  await mixReports.settle(env, input.from, input.to, input.status, null);
  return data({ settled: true });
}

async function reports(env: AdminEnv, url: URL): Promise<Response> {
  const status = ["open", "resolved", "dismissed"].includes(url.searchParams.get("status") ?? "") ? url.searchParams.get("status")! : "open";
  const [pairs, releases, corrections] = await Promise.all([
    mixReports.openPairs(env, status, 200, true),
    mixReports.perRelease(env),
    one(env, "SELECT COUNT(*) AS n FROM mix_corrections"),
  ]);
  return data({ status, pairs, releases, corrections });
}

// ---- Analysed songs, with their names.

// YouTube lookups in one request, inside the Worker's limit on outside fetches.
const LOOKUPS_AT_ONCE = 40;
// A song YouTube couldn't name is asked again after this.
const RENAME_AFTER_MS = 7 * DAY_MS;

type Name = { title: string; artist: string } | null;

/** Names for songs from what the server already holds: shared transitions and DJ mixes. */
async function knownNames(env: AdminEnv, ids: Set<string>): Promise<Map<string, Name>> {
  const found = new Map<string, Name>();
  const [shared, dj] = await Promise.all([
    env.DB.prepare("SELECT recipe FROM transitions").all(),
    env.DB.prepare("SELECT data FROM dj_mixes").all(),
  ]);
  const take = (song: any) => {
    const id = String(song?.video_id ?? song?.video ?? "");
    const title = String(song?.title ?? "").trim();
    if (!ids.has(id) || found.has(id) || !title || title === "Unknown song") return;
    const links = Array.isArray(song?.artist_links) ? song.artist_links.map((a: any) => a?.name ?? a?.[0]).filter(Boolean) : [];
    const artist = String(song?.artist ?? "") || links.join(", ") || String(song?.subtitle ?? "").split(" • ")[0];
    found.set(id, { title, artist: artist.trim() });
  };
  for (const r of shared.results as any[]) {
    try {
      const recipe = JSON.parse(r.recipe);
      take(recipe.out);
      take(recipe.in);
    } catch {}
  }
  for (const r of dj.results as any[]) {
    try {
      for (const mix of JSON.parse(r.data).mixes ?? []) for (const song of mix.songs ?? []) take(song);
    } catch {}
  }
  return found;
}

/** A song's title and artist from YouTube's public oEmbed, or null when it has none. */
async function lookUp(videoId: string): Promise<Name> {
  try {
    const watch = `https://www.youtube.com/watch?v=${videoId}`;
    const answer = await fetch(`https://www.youtube.com/oembed?format=json&url=${encodeURIComponent(watch)}`, { cf: { cacheTtl: 86400 } } as any);
    if (!answer.ok) return null;
    const body: any = await answer.json();
    const title = String(body?.title ?? "").trim();
    // A song's channel is "<artist> - Topic".
    return title ? { title, artist: String(body?.author_name ?? "").replace(/ - Topic$/, "").trim() } : null;
  } catch {
    return null;
  }
}

/** Fills in the songs' names, and tempo and key from their analysis files, where missing or out of date. */
async function describe(env: AdminEnv, rows: any[]) {
  const now = Date.now();
  const unnamed = rows.filter((r) => r.title == null && (Number(r.named) || 0) < now - RENAME_AFTER_MS);
  const stale = rows.filter((r) => r.info_version !== r.version);
  if (!unnamed.length && !stale.length) return;
  const names = new Map<string, Name>();
  if (unnamed.length) {
    for (const [id, name] of await knownNames(env, new Set(unnamed.map((r) => r.video_id)))) names.set(id, name);
    const ask = unnamed.filter((r) => !names.has(r.video_id)).slice(0, LOOKUPS_AT_ONCE);
    const answers = await Promise.all(ask.map((r) => lookUp(r.video_id)));
    ask.forEach((r, i) => names.set(r.video_id, answers[i]));
  }
  const info = new Map<string, { bpm: number | null; key: number | null }>();
  await Promise.all(
    stale.map(async (r) => {
      try {
        const file = await env.CLIPS.get(`analysis/${r.video_id}.json`);
        if (!file) return;
        const a = JSON.parse(await file.text());
        const bpm = Number(a.bpm);
        info.set(r.video_id, {
          bpm: Number.isFinite(bpm) && bpm > 0 ? bpm : null,
          key: Number.isInteger(a.key) && a.key >= 0 && a.key < 24 ? a.key : null,
        });
      } catch {}
    }),
  );
  const writes = [];
  for (const r of rows) {
    const named = names.has(r.video_id);
    const read = info.get(r.video_id);
    if (!named && !read) continue;
    if (named) {
      const name = names.get(r.video_id);
      r.title = name?.title ?? null;
      r.artist = name?.artist ?? null;
      r.named = now;
    }
    if (read) {
      r.bpm = read.bpm;
      r.song_key = read.key;
      r.info_version = r.version;
    }
    writes.push(
      env.DB.prepare(
        `INSERT INTO admin_songs (video_id, title, artist, named, bpm, song_key, info_version) VALUES (?, ?, ?, ?, ?, ?, ?)
         ON CONFLICT(video_id) DO UPDATE SET title = excluded.title, artist = excluded.artist, named = excluded.named,
           bpm = excluded.bpm, song_key = excluded.song_key, info_version = excluded.info_version`,
      ).bind(r.video_id, r.title ?? null, r.artist ?? null, Number(r.named) || 0, r.bpm ?? null, r.song_key ?? null, r.info_version ?? null),
    );
  }
  if (writes.length) await env.DB.batch(writes);
}

const SONG_SORTS: Record<string, string> = {
  newest: "ca.updated",
  title: "COALESCE(s.title, ca.video_id) COLLATE NOCASE",
  account: "COALESCE(p.username, a.email) COLLATE NOCASE",
  size: "ca.size",
  bpm: "s.bpm",
};

/**
 * What else is kept for the songs, by id: the vocals map's size, the verified
 * mixes and the open reports, in or out of each. Asked for the songs on the
 * page alone, as each is a few rows by index (the + keeps SQLite from going
 * through every open report instead).
 */
async function keptFor(env: AdminEnv, ids: string[]): Promise<Map<string, any>> {
  if (!ids.length) return new Map();
  const { results } = await env.DB.prepare(
    `SELECT j.value AS video_id,
            (SELECT size FROM voice_maps WHERE video_id = j.value) AS vocals,
            (SELECT COUNT(*) FROM mix_library WHERE from_id = j.value) + (SELECT COUNT(*) FROM mix_library WHERE to_id = j.value) AS mixes,
            (SELECT COUNT(*) FROM mix_reports WHERE from_id = j.value AND +status = 'open')
              + (SELECT COUNT(*) FROM mix_reports WHERE to_id = j.value AND status = 'open') AS reports
       FROM json_each(?) j`,
  ).bind(JSON.stringify(ids)).all();
  return new Map((results as any[]).map((r) => [r.video_id, r]));
}

// Every song in the community's analyses, or one account's, a page at a time.
async function songs(env: AdminEnv, url: URL): Promise<Response> {
  const raw = (url.searchParams.get("q") ?? "").trim().slice(0, 100);
  const q = raw.toLowerCase();
  const like = `%${q.replace(/[%_\\]/g, (c) => `\\${c}`)}%`;
  const sort = SONG_SORTS[url.searchParams.get("sort") ?? ""] ? (url.searchParams.get("sort") as string) : "newest";
  const given = url.searchParams.get("dir");
  const dir = given === "asc" || given === "desc" ? given.toUpperCase() : sort === "title" || sort === "account" ? "ASC" : "DESC";
  const account = url.searchParams.get("account") ?? "";
  const old = url.searchParams.get("old") === "1" ? 1 : 0;
  const at = pageOf(url);
  const newest = await one(env, "SELECT MAX(version) AS n FROM community_analyses");
  const from = `FROM community_analyses ca
    LEFT JOIN admin_songs s ON s.video_id = ca.video_id
    LEFT JOIN accounts a ON a.id = ca.account_id
    LEFT JOIN profiles p ON p.account_id = ca.account_id
    WHERE (? = '' OR s.title LIKE ? ESCAPE '\\' OR s.artist LIKE ? ESCAPE '\\' OR a.email LIKE ? ESCAPE '\\' OR p.username LIKE ? ESCAPE '\\' OR ca.video_id = ?)
      AND (? = '' OR ca.account_id = ?)`;
  const binds = [q, like, like, like, like, raw, account, account];
  // Both counts in one pass; with no search the joins are left out, as only
  // the search needs them (D1 bills every row a query reads).
  const counting = q || account
    ? env.DB.prepare(`SELECT COUNT(*) AS n, COALESCE(SUM(ca.version < ?), 0) AS old ${from}`).bind(newest, ...binds)
    : env.DB.prepare("SELECT COUNT(*) AS n, COALESCE(SUM(version < ?), 0) AS old FROM community_analyses").bind(newest);
  const [rows, counts] = await Promise.all([
    env.DB.prepare(
      `SELECT ca.video_id, ca.version, ca.updated, ca.size, ca.account_id, a.email, p.username, p.picture_hash,
              s.title, s.artist, s.named, s.bpm, s.song_key, s.info_version
         ${from} AND (? = 0 OR ca.version < ?)
        ORDER BY ${SONG_SORTS[sort]} ${dir} NULLS LAST, ca.video_id LIMIT ? OFFSET ?`,
    ).bind(...binds, old, newest, PER_PAGE, (at - 1) * PER_PAGE).all(),
    counting.first<{ n: number; old: number }>(),
  ]);
  const all = counts?.n ?? 0, older = counts?.old ?? 0;
  const list = rows.results as any[];
  const [kept] = await Promise.all([keptFor(env, list.map((r) => r.video_id)), describe(env, list)]);
  return data({
    songs: list.map((r) => ({
      video_id: r.video_id, version: r.version, updated: r.updated, size: r.size,
      vocals: kept.get(r.video_id)?.vocals ?? null, mixes: kept.get(r.video_id)?.mixes ?? 0, reports: kept.get(r.video_id)?.reports ?? 0,
      account_id: r.account_id, email: r.email, username: r.username, picture_hash: r.picture_hash,
      title: r.title, artist: r.artist, looked_up: Number(r.named) > 0, bpm: r.bpm, key: r.song_key,
    })),
    total: old ? older : all,
    counts: { all, old: older },
    newest,
    page: at, per: PER_PAGE, sort, dir: dir.toLowerCase(), old: !!old,
  });
}

// Names for the songs a page shows that its own load had no lookups left
// for (one request may only make so many), asked for by the page itself.
async function songNames(env: AdminEnv, url: URL): Promise<Response> {
  const ids = [...new Set((url.searchParams.get("ids") ?? "").split(","))].filter((id) => /^[\w-]{11}$/.test(id)).slice(0, LOOKUPS_AT_ONCE);
  if (!ids.length) return data({ names: [] });
  const { results } = await env.DB.prepare(
    `SELECT ca.video_id, ca.version, s.title, s.artist, s.named, s.bpm, s.song_key, s.info_version
       FROM community_analyses ca LEFT JOIN admin_songs s ON s.video_id = ca.video_id
      WHERE ca.video_id IN (${ids.map(() => "?").join(",")})`,
  ).bind(...ids).all();
  const rows = results as any[];
  await describe(env, rows);
  return data({ names: rows.map((r) => ({ video_id: r.video_id, title: r.title, artist: r.artist })) });
}

// The shared transition links still live, newest first.
async function sharedTransitions(env: AdminEnv, url: URL): Promise<Response> {
  const now = Date.now();
  const at = pageOf(url);
  const [rows, total] = await Promise.all([
    env.DB.prepare(
      `SELECT t.id, t.recipe, t.created, t.expires, t.has_clip, t.account_id, a.email, p.username, p.picture_hash
         FROM transitions t
         LEFT JOIN accounts a ON a.id = t.account_id
         LEFT JOIN profiles p ON p.account_id = t.account_id
        WHERE t.expires > ? ORDER BY t.created DESC LIMIT ? OFFSET ?`,
    ).bind(now, PER_PAGE, (at - 1) * PER_PAGE).all(),
    one(env, "SELECT COUNT(*) AS n FROM transitions WHERE expires > ?", now),
  ]);
  const song = (s: any) => ({ video_id: String(s?.video_id ?? ""), title: String(s?.title ?? ""), artist: String(s?.artist ?? "") });
  return data({
    transitions: (rows.results as any[]).map((r) => {
      let recipe: any = {};
      try {
        recipe = JSON.parse(r.recipe);
      } catch {}
      return {
        id: r.id, created: r.created, expires: r.expires, has_clip: !!r.has_clip,
        account_id: r.account_id, email: r.email, username: r.username, picture_hash: r.picture_hash,
        out: song(recipe.out), in: song(recipe.in), link: `${SITE}/t/${r.id}`,
      };
    }),
    total, page: at, per: PER_PAGE,
  });
}

// Each account's latest Tonearm Mixes: the day, its scenes and their sizes. Never the songs.
async function djMixes(env: AdminEnv, url: URL): Promise<Response> {
  const at = pageOf(url);
  const [rows, total] = await Promise.all([
    env.DB.prepare(
      `SELECT d.account_id, d.day, d.updated, d.remakes, d.data, a.email, p.username, p.picture_hash
         FROM dj_mixes d
         LEFT JOIN accounts a ON a.id = d.account_id
         LEFT JOIN profiles p ON p.account_id = d.account_id
        ORDER BY d.updated DESC LIMIT ? OFFSET ?`,
    ).bind(PER_PAGE, (at - 1) * PER_PAGE).all(),
    one(env, "SELECT COUNT(*) AS n FROM dj_mixes"),
  ]);
  return data({
    mixes: (rows.results as any[]).map((r) => {
      let saved: any = {};
      try {
        saved = JSON.parse(r.data);
      } catch {}
      return {
        account_id: r.account_id, email: r.email, username: r.username, picture_hash: r.picture_hash, day: r.day, updated: r.updated,
        remakes: Number(r.remakes) || 0, maker: String(saved?.maker ?? ""),
        scenes: (Array.isArray(saved?.mixes) ? saved.mixes : []).map((m: any) => ({
          name: String(m?.title || m?.scene || "Untitled"),
          songs: Array.isArray(m?.songs) ? m.songs.length : 0,
        })),
      };
    }),
    total, page: at, per: PER_PAGE,
  });
}

// The mixes developers verified into the shared library, newest first, each
// with its two songs' names and who shared it.
async function verifiedMixes(env: AdminEnv, url: URL): Promise<Response> {
  const at = pageOf(url);
  const [rows, total] = await Promise.all([
    env.DB.prepare(
      `SELECT m.from_id, m.to_id, m.shared, m.account_id, a.email, p.username, p.picture_hash,
              f.title AS from_title, f.artist AS from_artist, f.named AS from_named, f.bpm AS from_bpm, f.song_key AS from_key, f.info_version AS from_info,
              t.title AS to_title, t.artist AS to_artist, t.named AS to_named, t.bpm AS to_bpm, t.song_key AS to_key, t.info_version AS to_info
         FROM mix_library m
         LEFT JOIN accounts a ON a.id = m.account_id
         LEFT JOIN profiles p ON p.account_id = m.account_id
         LEFT JOIN admin_songs f ON f.video_id = m.from_id
         LEFT JOIN admin_songs t ON t.video_id = m.to_id
        ORDER BY m.shared DESC LIMIT ? OFFSET ?`,
    ).bind(PER_PAGE, (at - 1) * PER_PAGE).all(),
    one(env, "SELECT COUNT(*) AS n FROM mix_library"),
  ]);
  const list = rows.results as any[];
  // Songs the dashboard hasn't named yet are named now, as on the Songs page.
  const unnamed = new Map<string, any>();
  for (const r of list) {
    for (const side of ["from", "to"]) {
      if (r[`${side}_title`] == null) {
        unnamed.set(r[`${side}_id`], {
          video_id: r[`${side}_id`], title: null, artist: null, named: Number(r[`${side}_named`]) || 0,
          bpm: r[`${side}_bpm`] ?? null, song_key: r[`${side}_key`] ?? null, info_version: r[`${side}_info`] ?? null, version: r[`${side}_info`] ?? null,
        });
      }
    }
  }
  if (unnamed.size) await describe(env, [...unnamed.values()]);
  return data({
    mixes: list.map((r) => ({
      from: r.from_id, to: r.to_id, shared: r.shared,
      from_title: r.from_title ?? unnamed.get(r.from_id)?.title ?? null, from_artist: r.from_artist ?? unnamed.get(r.from_id)?.artist ?? null,
      to_title: r.to_title ?? unnamed.get(r.to_id)?.title ?? null, to_artist: r.to_artist ?? unnamed.get(r.to_id)?.artist ?? null,
      account_id: r.account_id, email: r.email, username: r.username, picture_hash: r.picture_hash,
    })),
    total, page: at, per: PER_PAGE,
  });
}

// Each Party being hosted, with its host and how many are listening.
async function parties(env: AdminEnv): Promise<Response> {
  const { results } = await env.DB.prepare(
    `SELECT h.code, h.name, h.started, h.account_id, a.email, p.username, p.picture_hash
       FROM hosting h
       LEFT JOIN accounts a ON a.id = h.account_id
       LEFT JOIN profiles p ON p.account_id = h.account_id
      ORDER BY h.started DESC LIMIT ?`,
  ).bind(LIVE_PARTIES).all();
  const list = await Promise.all(
    (results as any[]).map(async (h) => {
      let members: number | null = null;
      let name = h.name;
      try {
        const answer = await env.PARTY.get(env.PARTY.idFromName(h.code)).fetch(new Request("https://party/summary"));
        if (answer.ok) {
          const s: any = await answer.json();
          members = Number(s.members) || 0;
          name = s.name || name;
        }
      } catch {}
      return { name, started: h.started, account_id: h.account_id, email: h.email, username: h.username, picture_hash: h.picture_hash, members };
    }),
  );
  return data({ parties: list, listeners: list.reduce((t, p) => t + (p.members ?? 0), 0) });
}

// Every table, what it holds, for the Storage page.
const TABLES: [string, string][] = [
  ["accounts", "Tonearm accounts"],
  ["devices", "Devices signed in to an account"],
  ["settings", "Settings kept in sync"],
  ["codes", "Sign-in codes waiting to be used"],
  ["code_sends", "Sign-in emails sent, for the limit"],
  ["pair_codes", "QR sign-in codes waiting"],
  ["pair_fails", "Wrong QR codes tried, for the limit"],
  ["party_fails", "Wrong Party codes tried, for the limit"],
  ["profiles", "Usernames and pictures"],
  ["friends", "Friendships and requests"],
  ["friend_sends", "Friend requests sent, for the limit"],
  ["activity", "What each account plays, for Friend activity"],
  ["hosting", "Parties being hosted"],
  ["asks", "Party invites and asks to join"],
  ["discord_links", "Linked Discord accounts"],
  ["discord_pending", "Discord links being made"],
  ["analyses", "Old per-account analyses (no longer written)"],
  ["community_analyses", "Shared song analyses"],
  ["dj_mixes", "Each account's Tonearm Mixes"],
  ["transitions", "Shared transition links"],
  ["listening", "Weeks of plays, for listening stats"],
  ["listening_cleared", "Accounts that cleared their plays"],
  ["mix_library", "Verified mixes, played for everyone"],
  ["mix_reports", "Mixes reported as sounding off"],
  ["voice_maps", "Shared vocals maps"],
  ["daily_stats", "The dashboard's daily snapshots"],
  ["server_events", "Errors and limit hits, 30 days"],
  ["admin_sessions", "Dashboard sign-ins"],
  ["admin_songs", "The dashboard's song names"],
];

async function storage(env: AdminEnv): Promise<Response> {
  const counts = await Promise.all(
    TABLES.map(([table]) =>
      env.DB.prepare(`SELECT COUNT(*) AS n FROM ${table}`).first().then((r: any) => Number(r?.n) || 0).catch(() => null),
    ),
  );
  const probe = await env.DB.prepare("SELECT 1").run();
  const files = { analyses: { files: 0, bytes: 0 }, vocals: { files: 0, bytes: 0 }, clips: { files: 0, bytes: 0 }, other: { files: 0, bytes: 0 } };
  let cursor: string | undefined;
  let complete = false;
  for (let i = 0; i < 20; i++) {
    const page = await env.CLIPS.list({ cursor, limit: 1000 });
    for (const o of page.objects) {
      const group = o.key.startsWith("analysis/") ? files.analyses : o.key.startsWith("voice/") ? files.vocals : o.key.endsWith(".mp3") ? files.clips : files.other;
      group.files++;
      group.bytes += Number(o.size) || 0;
    }
    if (!page.truncated) {
      complete = true;
      break;
    }
    cursor = page.cursor;
  }
  return data({
    database_bytes: Number(probe?.meta?.size_after) || null,
    tables: TABLES.map(([name, about], i) => ({ name, about, rows: counts[i] })),
    files,
    files_complete: complete,
  });
}

/** The landing page's file at `path`, kept a day. */
export async function siteFile(path: string, type: string): Promise<Response> {
  const file = await fetch(SITE + path, { cf: { cacheTtl: 86400 } } as any);
  return new Response(file.body, {
    status: file.status,
    headers: { "content-type": type, "cache-control": "public, max-age=86400" },
  });
}

// The signed-in GitHub account's picture, fetched here so the page's own
// address serves every image.
async function avatar(githubId: number): Promise<Response> {
  const picture = await fetch(`https://avatars.githubusercontent.com/u/${githubId}?s=80`, { cf: { cacheTtl: 3600 } } as any);
  if (!picture.ok) return new Response(null, { status: 404 });
  return new Response(picture.body, {
    headers: { "content-type": picture.headers.get("content-type") ?? "image/png", "cache-control": "private, max-age=3600" },
  });
}

/** Answers everything on the admin address. */
export async function handle(req: Request, env: AdminEnv): Promise<Response> {
  const url = new URL(req.url);
  const path = url.pathname.replace(/\/+$/, "") || "/";
  if (path === "/logo.svg" || path === "/favicon.svg" || path === "/favicon.ico") return siteFile("/logo.svg", "image/svg+xml");
  if (/^\/fonts\/[\w.-]+\.ttf$/.test(path)) return siteFile(path, "font/ttf");
  if (path === "/login" && req.method === "GET") return startSignIn(env, url);
  if (path === "/callback" && req.method === "GET") return finishSignIn(req, env, url);
  if (path === "/logout" && req.method === "POST") return signOut(req, env);

  const who = await admin(req, env);
  if (!path.startsWith("/api/") && path !== "/avatar") {
    if (req.method !== "GET") return page(SIGN_IN_PAGE("", "/"), 405);
    const status = PAGES.test(path) ? 200 : 404;
    return who ? page(PAGE(who.login), status) : page(SIGN_IN_PAGE("", backTo(url.pathname + url.search)), status);
  }
  if (!who) return data({ error: "sign in first" }, 401);
  if (req.method === "POST" && sameSite(req, env)) {
    const change = path.match(/^\/api\/accounts\/([^/]+)\/(developer|live-dj)$/);
    if (change) return setSwitch(req, env, decodeURIComponent(change[1]), change[2], who.login);
    if (path === "/api/reports/settle") return settleReports(req, env);
  }
  if (req.method !== "GET") return data({ error: "read-only" }, 405);
  if (path === "/api/reports") return reports(env, url);
  if (path === "/avatar") return avatar(who.githubId);
  if (path === "/api/summary") return summary(env);
  if (path === "/api/history") return history(env, url);
  if (path === "/api/devices") return devices(env);
  if (path === "/api/live") return live(env);
  if (path === "/api/health") return health(env, url);
  if (path === "/api/events") return events(env, url);
  if (path === "/api/accounts") return accounts(env, url);
  if (path === "/api/songs") return songs(env, url);
  if (path === "/api/song-names") return songNames(env, url);
  if (path === "/api/transitions") return sharedTransitions(env, url);
  if (path === "/api/dj") return djMixes(env, url);
  if (path === "/api/verified") return verifiedMixes(env, url);
  if (path === "/api/parties") return parties(env);
  if (path === "/api/storage") return storage(env);
  if (path.startsWith("/api/pictures/")) return picture(env, decodeURIComponent(path.slice("/api/pictures/".length)), url);
  if (path.startsWith("/api/accounts/")) return account(env, decodeURIComponent(path.slice("/api/accounts/".length)));
  return data({ error: "not found" }, 404);
}

/** Notes an error the server hit, or a request it turned away for going too fast. */
export async function logEvent(env: AdminEnv, kind: "error" | "limit", req: Request, status: number, message: string) {
  try {
    // The path without ids, so the same route groups together.
    const path = new URL(req.url).pathname.replace(/\/[A-Za-z0-9_-]{16,}/g, "/…").slice(0, 120);
    await env.DB.prepare("INSERT INTO server_events (at, kind, path, status, message) VALUES (?, ?, ?, ?, ?)")
      .bind(Date.now(), kind, `${req.method} ${path}`, status, message.slice(0, 2000))
      .run();
  } catch (e) {
    console.error("noting a server event failed:", e);
  }
}

/** The daily cron's part: today's totals kept, and old events and sign-ins let go. */
export async function daily(env: AdminEnv): Promise<void> {
  const now = Date.now();
  const day = new Date(now).toISOString().slice(0, 10);
  await env.DB.prepare("INSERT OR REPLACE INTO daily_stats (day, data) VALUES (?, ?)")
    .bind(day, JSON.stringify(await totals(env, now)))
    .run();
  await env.DB.batch([
    env.DB.prepare("DELETE FROM server_events WHERE at < ?").bind(now - EVENTS_KEPT_MS),
    // Yesterday's upload counts are done with once its day is over.
    env.DB.prepare("DELETE FROM analysis_uploads WHERE day < ?").bind(day),
    env.DB.prepare("DELETE FROM admin_sessions WHERE expires < ?").bind(now),
  ]);
}

/**
 * Names songs nobody has paged to yet, newest first, so searching by title
 * finds more: as many as one run may look up, so the hourly cron
 * (wrangler.jsonc) runs it.
 */
export async function nameSongs(env: AdminEnv): Promise<void> {
  try {
    const { results } = await env.DB.prepare(
      `SELECT ca.video_id, ca.version, s.title, s.artist, s.named, s.bpm, s.song_key, s.info_version
         FROM community_analyses ca LEFT JOIN admin_songs s ON s.video_id = ca.video_id
        WHERE s.video_id IS NULL OR (s.title IS NULL AND s.named < ?)
        ORDER BY ca.updated DESC LIMIT ?`,
    ).bind(Date.now() - RENAME_AFTER_MS, LOOKUPS_AT_ONCE).all();
    await describe(env, results as any[]);
  } catch (e) {
    console.error("naming songs failed:", e);
  }
}
