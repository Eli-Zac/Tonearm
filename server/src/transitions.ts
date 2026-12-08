// Shared transitions (docs/transition-share.md): a mix between two songs,
// kept as its recipe (the songs and the plan, which Open in Tonearm plays)
// and a short MP3 the app rendered (which the link's page plays). Sharing
// needs a sign-in; opening a link needs nothing. Everything goes after
// 30 days.

export interface TransitionsEnv {
  DB: any; // D1Database
  CLIPS: any; // R2Bucket of the MP3s, one per share, keyed by its id
}

export interface TransitionsSession {
  account_id: string;
}

const LIFE_MS = 30 * 24 * 3_600_000;
const SHARES_PER_DAY = 20;
const MAX_RECIPE = 64 * 1024;
const MAX_CLIP = 2 * 1024 * 1024;
const MAX_TEXT = 200;
// Long enough not to be guessed, short enough to read out.
const ID_LENGTH = 10;
const ID_LETTERS = "abcdefghijkmnpqrstuvwxyzABCDEFGHJKLMNPQRSTUVWXYZ23456789";

class Oops extends Error {
  constructor(public status: number, message: string) {
    super(message);
  }
}

const OPEN = {
  "access-control-allow-origin": "*",
  "access-control-allow-methods": "GET",
  "access-control-allow-headers": "range",
  "access-control-expose-headers": "content-length, content-range, accept-ranges",
};

const json = (body: unknown, status = 200, extra: Record<string, string> = {}) =>
  new Response(JSON.stringify(body), {
    status,
    headers: { "content-type": "application/json", "cache-control": "no-store", ...extra },
  });

function newId(): string {
  const bytes = crypto.getRandomValues(new Uint8Array(ID_LENGTH));
  return [...bytes].map((b) => ID_LETTERS[b % ID_LETTERS.length]).join("");
}

function cleanId(value: string): string {
  if (!/^[A-Za-z0-9]{6,20}$/.test(value)) throw new Oops(404, "no such transition");
  return value;
}

const text = (value: unknown): string => String(value ?? "").trim().slice(0, MAX_TEXT);
const seconds = (value: unknown): number => {
  const n = Number(value);
  return Number.isFinite(n) && n >= 0 && n < 24 * 3600 ? n : 0;
};

/** One song of a recipe, keeping only what the page and the app read. */
function song(value: any): Record<string, unknown> {
  const id = String(value?.video_id ?? "");
  if (!/^[A-Za-z0-9_-]{6,20}$/.test(id)) throw new Oops(400, "each song needs its video id");
  const cover = text(value?.cover);
  // The song as the apps pass songs about (artists' and album's pages and
  // all), so Open in Tonearm has what a played song needs.
  const item = value?.item && typeof value.item === "object" && JSON.stringify(value.item).length <= 8 * 1024 ? value.item : null;
  return {
    video_id: id,
    title: text(value?.title) || "Unknown song",
    artist: text(value?.artist),
    cover: /^https:\/\//.test(cover) ? cover : "",
    length: seconds(value?.length),
    item,
  };
}

/** What is stored of a share as the app sent it: the songs, the plan and where the mix is in the clip. */
function recipe(value: any): Record<string, unknown> {
  if (!value || typeof value !== "object") throw new Oops(400, "send a JSON object");
  if (!value.plan || typeof value.plan !== "object") throw new Oops(400, "send the plan");
  const span = value.span ?? {};
  const length = Math.min(seconds(span.length), 60);
  const from = Math.min(seconds(span.from), length);
  const to = Math.min(Math.max(seconds(span.to), from), length);
  // The app's transition settings, which it plays the mix by.
  const settings = typeof value.settings === "string" && value.settings.length <= 8 * 1024 ? value.settings : null;
  return { out: song(value.out), in: song(value.in), plan: value.plan, settings, span: { from, to, length }, auto: !!value.auto };
}

// POST /v1/transitions {out, in, plan, span, auto}  (signed in)  ->  {id, link, expires}
async function create(s: TransitionsSession, env: TransitionsEnv, req: Request, linkBase: string): Promise<Response> {
  const raw = await req.text();
  if (raw.length > MAX_RECIPE) throw new Oops(413, "too large");
  let parsed: any;
  try {
    parsed = JSON.parse(raw);
  } catch {
    throw new Oops(400, "send a JSON object");
  }
  const stored = JSON.stringify(recipe(parsed));
  const now = Date.now();
  const today = await env.DB.prepare("SELECT COUNT(*) AS n FROM transitions WHERE account_id = ? AND created > ?")
    .bind(s.account_id, now - 24 * 3_600_000)
    .first();
  if ((today?.n ?? 0) >= SHARES_PER_DAY) throw new Oops(429, "that's 20 shares today: try again tomorrow");
  const id = newId();
  const expires = now + LIFE_MS;
  await env.DB.prepare(
    "INSERT INTO transitions (id, account_id, recipe, created, expires, has_clip) VALUES (?, ?, ?, ?, ?, 0)",
  )
    .bind(id, s.account_id, stored, now, expires)
    .run();
  return json({ id, link: `${linkBase}${id}`, expires });
}

// PUT /v1/transitions/<id>/clip  (signed in, the one who shared it)  body: the MP3
async function putClip(s: TransitionsSession, env: TransitionsEnv, req: Request, id: string): Promise<Response> {
  const row = await env.DB.prepare("SELECT account_id FROM transitions WHERE id = ?").bind(id).first();
  if (!row || row.account_id !== s.account_id) throw new Oops(404, "no such transition");
  if (Number(req.headers.get("content-length") ?? 0) > MAX_CLIP) throw new Oops(413, "the clip is too large");
  const bytes = new Uint8Array(await req.arrayBuffer());
  if (bytes.length === 0 || bytes.length > MAX_CLIP) throw new Oops(413, "the clip is too large");
  // An MP3 starts with a frame (0xFFE…) or an ID3 tag.
  const mp3 = (bytes[0] === 0xff && (bytes[1] & 0xe0) === 0xe0) || (bytes[0] === 0x49 && bytes[1] === 0x44 && bytes[2] === 0x33);
  if (!mp3) throw new Oops(400, "send an MP3");
  await env.CLIPS.put(`${id}.mp3`, bytes, { httpMetadata: { contentType: "audio/mpeg" } });
  await env.DB.prepare("UPDATE transitions SET has_clip = 1 WHERE id = ?").bind(id).run();
  return json({ ok: true });
}

// GET /v1/transitions/<id>  (open)  ->  {id, out, in, plan, span, auto, by, created, expires, clip}
async function read(env: TransitionsEnv, id: string, apiBase: string): Promise<Response> {
  const row = await env.DB.prepare(
    `SELECT t.recipe, t.created, t.expires, t.has_clip, p.display_name
       FROM transitions t LEFT JOIN profiles p ON p.account_id = t.account_id
      WHERE t.id = ? AND t.expires > ?`,
  )
    .bind(id, Date.now())
    .first();
  if (!row) throw new Oops(404, "this link has expired or never was");
  return json(
    {
      id,
      ...JSON.parse(row.recipe),
      by: row.display_name ?? null,
      created: row.created,
      expires: row.expires,
      clip: row.has_clip ? `${apiBase}/v1/transitions/${id}/clip` : null,
    },
    200,
    OPEN,
  );
}

// GET /v1/transitions/<id>/clip  (open; Range for seeking)
async function getClip(env: TransitionsEnv, req: Request, id: string): Promise<Response> {
  const live = await env.DB.prepare("SELECT 1 FROM transitions WHERE id = ? AND expires > ? AND has_clip = 1")
    .bind(id, Date.now())
    .first();
  if (!live) throw new Oops(404, "this clip has expired");
  const range = req.headers.get("range");
  const object = await env.CLIPS.get(`${id}.mp3`, range ? { range: req.headers } : {});
  if (!object) throw new Oops(404, "this clip has expired");
  const headers: Record<string, string> = {
    ...OPEN,
    "content-type": "audio/mpeg",
    "accept-ranges": "bytes",
    "cache-control": "public, max-age=3600",
  };
  if (range && object.range) {
    const start = object.range.offset ?? 0;
    const length = object.range.length ?? object.size - start;
    headers["content-range"] = `bytes ${start}-${start + length - 1}/${object.size}`;
    headers["content-length"] = String(length);
    return new Response(object.body, { status: 206, headers });
  }
  headers["content-length"] = String(object.size);
  return new Response(object.body, { headers });
}

// GET /v1/transitions  (signed in)  ->  {transitions: [{id, out, in, created, expires}]}
async function list(s: TransitionsSession, env: TransitionsEnv, linkBase: string): Promise<Response> {
  const { results } = await env.DB.prepare(
    "SELECT id, recipe, created, expires FROM transitions WHERE account_id = ? AND expires > ? ORDER BY created DESC LIMIT 100",
  )
    .bind(s.account_id, Date.now())
    .all();
  return json({
    transitions: results.map((r: any) => {
      const { out, in: inn } = JSON.parse(r.recipe);
      return { id: r.id, link: `${linkBase}${r.id}`, out, in: inn, created: r.created, expires: r.expires };
    }),
  });
}

// DELETE /v1/transitions/<id>  (signed in, the one who shared it)
async function remove(s: TransitionsSession, env: TransitionsEnv, id: string): Promise<Response> {
  const done = await env.DB.prepare("DELETE FROM transitions WHERE id = ? AND account_id = ?").bind(id, s.account_id).run();
  if (!done.meta?.changes) throw new Oops(404, "no such transition");
  await env.CLIPS.delete(`${id}.mp3`);
  return json({ ok: true });
}

/** Deletes what is past its 30 days: the cron's daily run. */
export async function sweep(env: TransitionsEnv): Promise<number> {
  const { results } = await env.DB.prepare("SELECT id FROM transitions WHERE expires <= ? LIMIT 500").bind(Date.now()).all();
  if (!results.length) return 0;
  const ids: string[] = results.map((r: any) => r.id);
  await env.CLIPS.delete(ids.map((id) => `${id}.mp3`));
  await env.DB.batch(ids.map((id) => env.DB.prepare("DELETE FROM transitions WHERE id = ?").bind(id)));
  return ids.length;
}

async function guard(run: () => Promise<Response | null>): Promise<Response | null> {
  try {
    return await run();
  } catch (e) {
    if (e instanceof Oops) return json({ error: e.message }, e.status, OPEN);
    throw e;
  }
}

/** Open routes: a share's recipe and its clip, for the page and for Open in Tonearm. */
export function openRoute(req: Request, env: TransitionsEnv, path: string, apiBase: string): Promise<Response | null> {
  return guard(async () => {
    const m = path.match(/^\/v1\/transitions\/([^/]+)(\/clip)?$/);
    if (!m) return null;
    if (req.method === "OPTIONS") {
      return new Response(null, { status: 204, headers: { ...OPEN, "access-control-max-age": "86400" } });
    }
    if (req.method !== "GET" && req.method !== "HEAD") return null;
    const id = cleanId(decodeURIComponent(m[1]));
    return m[2] ? getClip(env, req, id) : read(env, id, apiBase);
  });
}

/** Signed-in routes: sharing, the list of your shares, deleting one. */
export function route(
  req: Request,
  env: TransitionsEnv,
  path: string,
  s: TransitionsSession,
  linkBase: string,
): Promise<Response | null> {
  return guard(async () => {
    const method = req.method;
    if (path === "/v1/transitions" && method === "POST") return create(s, env, req, linkBase);
    if (path === "/v1/transitions" && method === "GET") return list(s, env, linkBase);
    const m = path.match(/^\/v1\/transitions\/([^/]+)(\/clip)?$/);
    if (!m) return null;
    const id = cleanId(decodeURIComponent(m[1]));
    if (m[2] && method === "PUT") return putClip(s, env, req, id);
    if (!m[2] && method === "DELETE") return remove(s, env, id);
    return null;
  });
}
