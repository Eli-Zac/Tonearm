// Discord presence through the account: an account links its Discord once
// (Discord's own sign-in, through the Social SDK's presence scopes), then
// whichever of its devices plays sends what it plays here, and this server
// sets it on Discord as a headless session. No Discord app has to run
// anywhere. A headless session lasts 20 minutes unless it is set again, so
// a playing device sends its status again every few minutes.
//
// The sign-in asks for `openid` and `sdk.social_layer_presence`. That bundle
// covers setting and reading activities, the account's name, and its friends
// list (read and change), but not messages or servers. Its tokens are kept
// encrypted (AES-GCM, key in the DISCORD_TOKEN_KEY secret, outside the
// database), so the database alone gives nothing usable; without the secret,
// linking is refused rather than storing them in the clear.
// Headless sessions are documented by the community
// (docs.discord.food), not by Discord: if Discord changes them, the apps
// fall back to showing presence through a Discord app on the device.

export interface DiscordEnv {
  DB: any; // D1Database
  BASE_HOST: string;
  /** Tonearm's Discord application ID. Unset: Discord linking is off. */
  DISCORD_APP?: string;
  /** Secret: 32 random bytes, base64, the key Discord tokens are encrypted
   *  with. Unset: Discord linking is off. */
  DISCORD_TOKEN_KEY?: string;
  /** Testing only (.dev.vars): the callback address of a local copy. */
  DISCORD_REDIRECT?: string;
  /** Where Party links point: a Listen along button may open only these. */
  PARTY_LINK: string;
}

/** Linking needs both the application and the key. */
const ready = (env: DiscordEnv) => Boolean(env.DISCORD_APP && env.DISCORD_TOKEN_KEY);

async function cipherKey(env: DiscordEnv): Promise<CryptoKey> {
  const raw = Uint8Array.from(atob(String(env.DISCORD_TOKEN_KEY ?? "").trim()), (c) => c.charCodeAt(0));
  if (raw.length !== 32) throw new Error("DISCORD_TOKEN_KEY must be 32 bytes, base64");
  return crypto.subtle.importKey("raw", raw, "AES-GCM", false, ["encrypt", "decrypt"]);
}

/** A token as stored: "v1:" then base64 of a 12-byte nonce and the
 *  ciphertext. The account id is bound in, so a stored token can't be moved
 *  to another account's row. */
async function seal(env: DiscordEnv, accountId: string, text: string): Promise<string> {
  const iv = crypto.getRandomValues(new Uint8Array(12));
  const sealed = new Uint8Array(
    await crypto.subtle.encrypt(
      { name: "AES-GCM", iv, additionalData: new TextEncoder().encode(accountId) },
      await cipherKey(env),
      new TextEncoder().encode(text),
    ),
  );
  const both = new Uint8Array(iv.length + sealed.length);
  both.set(iv);
  both.set(sealed, iv.length);
  return `v1:${btoa(String.fromCharCode(...both))}`;
}

async function unseal(env: DiscordEnv, accountId: string, stored: string): Promise<string> {
  if (!stored.startsWith("v1:")) throw new Error("not a sealed token");
  const both = Uint8Array.from(atob(stored.slice(3)), (c) => c.charCodeAt(0));
  const plain = await crypto.subtle.decrypt(
    { name: "AES-GCM", iv: both.slice(0, 12), additionalData: new TextEncoder().encode(accountId) },
    await cipherKey(env),
    both.slice(12),
  );
  return new TextDecoder().decode(plain);
}

export interface DiscordSession {
  account_id: string;
  device_id: string;
}

const API = "https://discord.com/api/v10";
const SCOPES = "openid sdk.social_layer_presence";
const PENDING_MS = 10 * 60_000;
const PENDING_MAX = 5; // sign-ins an account can have open at once
// Discord drops a headless session this long after it was last set.
const SESSION_LIFE_MS = 20 * 60_000;
// A session older than this is started afresh rather than updated, so an
// update never races Discord's own clean-up.
const SESSION_REUSE_MS = 18 * 60_000;
const UA = "Tonearm (https://tonearm.eli-zac.dev, 1)";

const json = (body: unknown, status = 200) =>
  new Response(JSON.stringify(body), {
    status,
    headers: { "content-type": "application/json", "cache-control": "no-store" },
  });

function b64url(bytes: Uint8Array): string {
  return btoa(String.fromCharCode(...bytes))
    .replace(/\+/g, "-")
    .replace(/\//g, "_")
    .replace(/=+$/, "");
}

const random = (n = 32) => b64url(crypto.getRandomValues(new Uint8Array(n)));

async function sha256(text: string): Promise<Uint8Array> {
  return new Uint8Array(await crypto.subtle.digest("SHA-256", new TextEncoder().encode(text)));
}

async function sha256hex(text: string): Promise<string> {
  return [...(await sha256(text))].map((b) => b.toString(16).padStart(2, "0")).join("");
}

/** Where Discord sends the browser back to. A copy run on this computer
 *  sets DISCORD_REDIRECT in .dev.vars (wrangler dev gives requests the live
 *  host, so the address can't be read off them); Discord must list both. */
function redirectUri(env: DiscordEnv): string {
  return env.DISCORD_REDIRECT || `https://${env.BASE_HOST}/v1/discord/callback`;
}

/** A form POST to Discord's OAuth2 endpoints. */
async function oauth(path: string, form: Record<string, string>): Promise<{ status: number; body: any }> {
  const res = await fetch(`${API}${path}`, {
    method: "POST",
    headers: { "content-type": "application/x-www-form-urlencoded", "user-agent": UA },
    body: new URLSearchParams(form).toString(),
  });
  let body: any = null;
  try {
    body = await res.json();
  } catch {}
  return { status: res.status, body };
}

async function discordCall(method: string, path: string, token: string, payload?: unknown): Promise<{ status: number; body: any }> {
  const res = await fetch(`${API}${path}`, {
    method,
    headers: {
      authorization: `Bearer ${token}`,
      "user-agent": UA,
      ...(payload === undefined ? {} : { "content-type": "application/json" }),
    },
    body: payload === undefined ? undefined : JSON.stringify(payload),
  });
  let body: any = null;
  try {
    body = await res.json();
  } catch {}
  return { status: res.status, body };
}

/** A small page for the browser tab the sign-in ends in. */
function page(title: string, text: string, ok: boolean): Response {
  const escape = (s: string) => s.replace(/[&<>"]/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" })[c]!);
  const html = `<!DOCTYPE html>
<html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">
<title>${escape(title)} · Tonearm</title>
<style>
body{margin:0;min-height:100vh;display:flex;align-items:center;justify-content:center;background:#08080a;color:#f5f5f7;
font-family:system-ui,-apple-system,"Segoe UI",Roboto,sans-serif}
main{max-width:420px;padding:32px;text-align:center}
svg{width:72px;height:72px}
h1{font-size:26px;margin:20px 0 10px;font-weight:800}
p{color:#9c9ca6;font-size:16px;line-height:1.5;margin:0}
.mark{display:inline-block;margin-top:22px;padding:6px 14px;border-radius:999px;font-size:14px;font-weight:600;
background:${ok ? "#5865f22e" : "#ff4f6d24"};color:${ok ? "#aab2ff" : "#ff8fa2"}}
</style></head><body><main>
<svg viewBox="0 0 64 64"><defs><linearGradient id="r" x1="0" y1="0" x2="1" y2="1"><stop offset="0" stop-color="#ff4a4a"/><stop offset="1" stop-color="#d91e2b"/></linearGradient></defs>
<circle cx="32" cy="32" r="30" fill="url(#r)"/><g fill="#fff"><path d="M10.6,28a3,3 0 0 1 6,0v8a3,3 0 0 1 -6,0z"/><path d="M19.8,22a3,3 0 0 1 6,0v20a3,3 0 0 1 -6,0z"/><path d="M29,16a3,3 0 0 1 6,0v32a3,3 0 0 1 -6,0z"/><path d="M38.2,22a3,3 0 0 1 6,0v20a3,3 0 0 1 -6,0z"/><path d="M47.4,28a3,3 0 0 1 6,0v8a3,3 0 0 1 -6,0z"/></g></svg>
<h1>${escape(title)}</h1><p>${escape(text)}</p>
<span class="mark">${ok ? "You can close this tab" : "Go back to Tonearm to try again"}</span>
</main></body></html>`;
  return new Response(html, {
    status: ok ? 200 : 400,
    headers: { "content-type": "text/html; charset=utf-8", "cache-control": "no-store" },
  });
}

// POST /v1/discord/link  (signed in)  ->  {url, expires_in}: the page to open
export async function startLink(s: DiscordSession, env: DiscordEnv, url: URL): Promise<Response> {
  if (!ready(env)) return json({ error: "Discord isn't set up on this server" }, 503);
  const now = Date.now();
  await env.DB.prepare("DELETE FROM discord_pending WHERE expires < ?").bind(now).run();
  const open = await env.DB.prepare("SELECT COUNT(*) AS n FROM discord_pending WHERE account_id = ?").bind(s.account_id).first();
  if (open.n >= PENDING_MAX) return json({ error: "too many Discord sign-ins open; wait a few minutes" }, 429);
  const state = random();
  const verifier = random(48);
  const challenge = b64url(await sha256(verifier));
  await env.DB.prepare("INSERT INTO discord_pending (state_hash, account_id, verifier, expires) VALUES (?, ?, ?, ?)")
    .bind(await sha256hex(state), s.account_id, verifier, now + PENDING_MS)
    .run();
  const authorize = new URL("https://discord.com/oauth2/authorize");
  authorize.search = new URLSearchParams({
    client_id: env.DISCORD_APP,
    response_type: "code",
    redirect_uri: redirectUri(env),
    scope: SCOPES,
    state,
    code_challenge: challenge,
    code_challenge_method: "S256",
  }).toString();
  return json({ url: authorize.toString(), expires_in: PENDING_MS / 1000 });
}

// GET /v1/discord/callback?code&state  (the browser, from Discord)  ->  a page
export async function finishLink(env: DiscordEnv, url: URL): Promise<Response> {
  const sorry = (text: string) => page("Discord wasn't linked", text, false);
  if (!ready(env)) return sorry("Discord isn't set up on this server.");
  const params = url.searchParams;
  if (params.get("error")) return sorry("Discord was cancelled, or it said no.");
  const code = params.get("code") ?? "";
  const state = params.get("state") ?? "";
  if (!code || !state) return sorry("Discord sent the browser back without a sign-in.");
  const now = Date.now();
  // Taking the sign-in and deleting it is one statement, so it works once.
  const pending = await env.DB.prepare(
    "DELETE FROM discord_pending WHERE state_hash = ? AND expires >= ? RETURNING account_id, verifier",
  )
    .bind(await sha256hex(state), now)
    .first();
  if (!pending) return sorry("This sign-in has expired. Start again from Tonearm.");

  const token = await oauth("/oauth2/token", {
    client_id: env.DISCORD_APP,
    grant_type: "authorization_code",
    code,
    redirect_uri: redirectUri(env),
    code_verifier: pending.verifier,
  });
  if (token.status !== 200 || !token.body?.access_token) {
    console.error("discord token exchange:", token.status, JSON.stringify(token.body));
    return sorry("Discord didn't accept the sign-in. Try again in a moment.");
  }
  const scopes = String(token.body.scope ?? "").split(" ");
  if (!scopes.includes("sdk.social_layer_presence")) {
    return sorry("Discord didn't allow Tonearm to set your status.");
  }
  const me = await discordCall("GET", "/oauth2/@me", token.body.access_token);
  const user = me.body?.user;
  if (me.status !== 200 || !user?.id) return sorry("Discord didn't say whose account it is. Try again.");
  const name = String(user.global_name || user.username || "your Discord");

  await env.DB.prepare(
    `INSERT INTO discord_links (account_id, user_id, username, access_token, refresh_token, expires, created)
     VALUES (?, ?, ?, ?, ?, ?, ?)
     ON CONFLICT(account_id) DO UPDATE SET user_id = excluded.user_id, username = excluded.username,
       access_token = excluded.access_token, refresh_token = excluded.refresh_token, expires = excluded.expires,
       session_token = NULL, session_device = NULL, session_at = NULL`,
  )
    .bind(
      pending.account_id,
      String(user.id),
      String(user.username ?? name),
      await seal(env, pending.account_id, token.body.access_token),
      await seal(env, pending.account_id, String(token.body.refresh_token ?? "")),
      now + Number(token.body.expires_in ?? 604800) * 1000,
      now,
    )
    .run();
  return page("Discord is linked", `Your Discord status shows what you play in Tonearm, as ${name}, on any of your devices.`, true);
}

interface Link {
  account_id: string;
  user_id: string;
  username: string;
  access_token: string;
  refresh_token: string;
  expires: number;
  session_token: string | null;
  session_device: string | null;
  session_at: number | null;
}

/** The account's link with its tokens opened. A link whose tokens can't be
 *  opened (the key changed) is useless and dropped: link again then. */
async function linkOf(env: DiscordEnv, accountId: string): Promise<Link | null> {
  const row: Link | null = await env.DB.prepare("SELECT * FROM discord_links WHERE account_id = ?").bind(accountId).first();
  if (!row || !ready(env)) return null;
  try {
    row.access_token = await unseal(env, accountId, row.access_token);
    row.refresh_token = await unseal(env, accountId, row.refresh_token);
    return row;
  } catch (e) {
    console.error("a Discord link's tokens couldn't be opened; dropping it:", e);
    await env.DB.prepare("DELETE FROM discord_links WHERE account_id = ?").bind(accountId).run();
    return null;
  }
}

/** Just whether the account has a link, and as whom, without opening tokens. */
const linkName = (env: DiscordEnv, accountId: string): Promise<{ username: string; user_id: string } | null> =>
  env.DB.prepare("SELECT username, user_id FROM discord_links WHERE account_id = ?").bind(accountId).first();

/** A fresh access token for the link, renewing it when it runs out within
 *  the minute. Null when Discord no longer takes the link (the user removed
 *  Tonearm from their authorized apps): the link is dropped then. */
async function accessToken(env: DiscordEnv, link: Link, force = false): Promise<string | null> {
  if (!force && link.expires - Date.now() > 60_000) return link.access_token;
  const answer = await oauth("/oauth2/token", {
    client_id: env.DISCORD_APP ?? "",
    grant_type: "refresh_token",
    refresh_token: link.refresh_token,
  });
  if (answer.status === 200 && answer.body?.access_token) {
    link.access_token = answer.body.access_token;
    link.refresh_token = String(answer.body.refresh_token ?? link.refresh_token);
    link.expires = Date.now() + Number(answer.body.expires_in ?? 604800) * 1000;
    await env.DB.prepare("UPDATE discord_links SET access_token = ?, refresh_token = ?, expires = ? WHERE account_id = ?")
      .bind(
        await seal(env, link.account_id, link.access_token),
        await seal(env, link.account_id, link.refresh_token),
        link.expires,
        link.account_id,
      )
      .run();
    return link.access_token;
  }
  if (answer.status === 400 || answer.status === 401) {
    console.error("discord refresh refused, dropping the link:", answer.status, JSON.stringify(answer.body));
    await env.DB.prepare("DELETE FROM discord_links WHERE account_id = ?").bind(link.account_id).run();
    return null;
  }
  // Discord is down or slow: try the old token, which may still work.
  return link.access_token;
}

// GET /v1/discord  (signed in)  ->  {linked, username?}
export async function linkStatus(s: DiscordSession, env: DiscordEnv): Promise<Response> {
  const link = ready(env) ? await linkName(env, s.account_id) : null;
  return json(link ? { linked: true, username: link.username, user_id: link.user_id } : { linked: false });
}

// DELETE /v1/discord  (signed in): clears the status, tells Discord to forget
// the sign-in, and forgets the link.
export async function unlink(s: DiscordSession, env: DiscordEnv): Promise<Response> {
  const link = await linkOf(env, s.account_id);
  if (!link) return json({ ok: true });
  try {
    const token = await accessToken(env, link);
    if (token && link.session_token) {
      await discordCall("POST", "/users/@me/headless-sessions/delete", token, { token: link.session_token });
    }
    await oauth("/oauth2/token/revoke", { client_id: env.DISCORD_APP ?? "", token: link.refresh_token, token_type_hint: "refresh_token" });
  } catch (e) {
    console.error("telling Discord about an unlink failed:", e);
  }
  await env.DB.prepare("DELETE FROM discord_links WHERE account_id = ?").bind(s.account_id).run();
  return json({ ok: true });
}

/** Discord rejects text shorter than two characters, and longer than 128. */
function line(value: unknown): string {
  const text = [...String(value ?? "").trim()].slice(0, 128).join("");
  return [...text].length < 2 ? `${text} `.padEnd(2, " ") : text;
}

/** The activity Discord shows, from what a device sent: the song (details),
 *  the artist (state), the album on the cover, and the song's start and end
 *  (Unix seconds), as the apps show it themselves. */
function activity(p: any, app: string, kind: string): unknown | null {
  const title = String(p?.title ?? "").trim();
  if (!title) return null;
  const start = Number(p.start);
  if (!Number.isFinite(start) || start <= 0) return null;
  const display = [0, 1, 2].includes(Number(p.display)) ? Number(p.display) : 1;
  const out: any = {
    type: 2, // Listening to
    name: "Tonearm",
    application_id: app,
    platform: kind === "phone" || kind === "tablet" ? "android" : "desktop",
    status_display_type: display,
    details: line(title),
    state: line(p.artist),
    timestamps: { start: Math.round(start * 1000) },
  };
  const end = Number(p.end);
  if (Number.isFinite(end) && end > start) out.timestamps.end = Math.round(end * 1000);
  const art = String(p.art ?? "");
  if (art.startsWith("https://") && art.length <= 1024) {
    out.assets = { large_image: art };
    const album = String(p.album ?? "").trim();
    if (album) out.assets.large_text = line(album);
    // The user's Last.fm play count, on a small Last.fm badge's hover text.
    const plays = String(p.plays ?? "").trim();
    if (plays) {
      out.assets.small_image = "https://tonearm.eli-zac.dev/lastfm.png";
      out.assets.small_text = line(plays);
    }
  }
  return out;
}

const clearSession = (env: DiscordEnv, accountId: string) =>
  env.DB.prepare("UPDATE discord_links SET session_token = NULL, session_device = NULL, session_at = NULL WHERE account_id = ?")
    .bind(accountId)
    .run();

// PUT /v1/discord/presence {presence: {title, artist, album, art, start, end, display} | null}
//   (signed in)  ->  {linked}
// What this device plays now, or null when it stopped or paused. A device
// clears only a status it set itself (or one Discord has dropped already),
// so another device's song stays up when this one pauses.
export async function setPresence(s: DiscordSession, env: DiscordEnv, input: any): Promise<Response> {
  const link = await linkOf(env, s.account_id);
  if (!link || !env.DISCORD_APP) return json({ linked: false });
  const now = Date.now();
  const p = input?.presence ?? null;

  if (p === null) {
    const mine = link.session_device === s.device_id || now - (link.session_at ?? 0) > SESSION_LIFE_MS;
    if (link.session_token && mine) {
      const token = await accessToken(env, link);
      if (!token) return json({ linked: false });
      const done = await discordCall("POST", "/users/@me/headless-sessions/delete", token, { token: link.session_token });
      if (done.status >= 300 && done.status !== 404) console.error("discord delete:", done.status, JSON.stringify(done.body));
      await clearSession(env, link.account_id);
    }
    return json({ linked: true });
  }

  const device = await env.DB.prepare("SELECT kind FROM devices WHERE id = ?").bind(s.device_id).first();
  const plain = activity(p, env.DISCORD_APP, device?.kind ?? "computer");
  if (!plain) return json({ error: "say what plays" }, 400);
  // A Listen along button for the Party this device hosts. Only a Party
  // link may go on it. Discord's own apps take buttons in two forms; a
  // status Discord refuses with a button goes again without it, so the
  // song still shows.
  const party = String(p.party ?? "");
  const partyCode = party.startsWith(env.PARTY_LINK) ? party.slice(env.PARTY_LINK.length) : "";
  const forms: unknown[] = /^[A-Z0-9]{3}-[A-Z0-9]{3}$/.test(partyCode)
    ? [
        { ...(plain as object), buttons: [{ label: "Listen along", url: party }] },
        { ...(plain as object), buttons: ["Listen along"], metadata: { button_urls: [party] } },
        plain,
      ]
    : [plain];

  let token = await accessToken(env, link);
  if (!token) return json({ linked: false });
  const reuse = link.session_token && now - (link.session_at ?? 0) < SESSION_REUSE_MS ? link.session_token : null;
  let shown = forms[0];
  const send = (t: string, session: string | null) =>
    discordCall("POST", "/users/@me/headless-sessions", t, { activities: [shown], ...(session ? { token: session } : {}) });

  let answer = await send(token, reuse);
  if (answer.status === 401) {
    token = await accessToken(env, link, true);
    if (!token) return json({ linked: false });
    answer = await send(token, reuse);
  }
  // Refused with a button: the next form of it, and last without, in the
  // same session (a new one would leave the old status up as a second).
  for (const form of forms.slice(1)) {
    if (!(answer.status === 400 || answer.status === 422)) break;
    console.error("discord refused the Listen along button:", answer.status, JSON.stringify(answer.body));
    shown = form;
    answer = await send(token, reuse);
  }
  // The session went (Discord dropped it, or it was deleted): start a new one.
  if (answer.status >= 400 && answer.status < 500 && answer.status !== 429 && reuse) {
    answer = await send(token, null);
  }
  if (answer.status !== 200 || !answer.body?.token) {
    console.error("discord headless session:", answer.status, JSON.stringify(answer.body));
    const wait = answer.status === 429 ? Number(answer.body?.retry_after ?? 5) : undefined;
    return json({ linked: true, error: "Discord didn't take the status", retry_after: wait }, 502);
  }
  await env.DB.prepare("UPDATE discord_links SET session_token = ?, session_device = ?, session_at = ? WHERE account_id = ?")
    .bind(answer.body.token, s.device_id, now, link.account_id)
    .run();
  return json({ linked: true });
}
