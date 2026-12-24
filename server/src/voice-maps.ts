// Voice maps (docs/voice-maps.md): where the singing is in a song, worked out
// once by a computer and read by every device that turns it down. The map is
// in R2 at voice/<video id>; voice_maps keeps its version, size and sender.
// The model that finds the singing is in R2 too, at models/<name>.

import { isDeveloper } from "./mix-reports";

export interface VoiceMapsEnv {
  DB: any; // D1Database
  CLIPS: any; // R2Bucket
}

const MAX_MAP = 4 * 1024 * 1024; // about 25 minutes of a song
const MAX_PIECES = 200;
const QUICK = 1; // the version of the quick model's maps
const TRIES = 4; // at saving a map while others of its song come in
const MAX_LIST = 100;
const MAX_ASKED = 500;
const MAPS_PER_DAY = 200; // new ones per account, in a UTC day
const MAX_TOTAL = 6 * 1024 * 1024 * 1024; // of the 10 GB R2 gives, which other files share

const answer = (body: unknown, status = 200) =>
  new Response(JSON.stringify(body), {
    status,
    headers: { "content-type": "application/json", "cache-control": "no-store" },
  });
const refuse = (status: number, error: string) => answer({ error }, status);

// GET /v1/models/<name>  ->  the voice model, for anyone: a Windows app fetches
// it the first time its listener turns the singing down.
export async function model(env: VoiceMapsEnv, path: string): Promise<Response | null> {
  const name = /^\/v1\/models\/([a-z0-9-]{1,40}\.onnx)$/.exec(path)?.[1];
  const object = name && (await env.CLIPS.get(`models/${name}`));
  if (!object) return null;
  return new Response(object.body, {
    headers: {
      "content-type": "application/octet-stream",
      "content-length": String(object.size),
      "cache-control": "public, max-age=31536000, immutable",
    },
  });
}

const file = (videoId: string) => `voice/${videoId}`;

/** The version of a whole map ("TVM" and a digit, the rate, then each piece's size and JPEG), or null for anything else. */
function mapVersion(bytes: Uint8Array): number | null {
  if (bytes.length < 12 || bytes[0] !== 0x54 || bytes[1] !== 0x56 || bytes[2] !== 0x4d) return null;
  const version = bytes[3] - 0x30;
  if (version < 1 || version > 9) return null;
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.length);
  const rate = view.getUint32(4, true);
  const pieces = view.getUint32(8, true);
  if (rate < 8_000 || rate > 192_000 || pieces < 1 || pieces > MAX_PIECES) return null;
  let at = 12;
  for (let i = 0; i < pieces; i++) {
    if (at + 6 > bytes.length || view.getUint16(at + 4) !== 0xffd8) return null;
    at += 4 + view.getUint32(at, true);
  }
  return at === bytes.length ? version : null;
}

// GET /v1/voice/<video id>[?above=1]  ->  the map, if its version is above that
async function read(env: VoiceMapsEnv, videoId: string, above: number): Promise<Response> {
  if (above > 0) {
    const held = await env.DB.prepare("SELECT version FROM voice_maps WHERE video_id = ?").bind(videoId).first();
    if ((held?.version ?? 0) <= above) return refuse(404, "no better voice map yet");
  }
  const object = await env.CLIPS.get(file(videoId));
  if (!object) return refuse(404, "no voice map yet");
  return new Response(object.body, {
    headers: { "content-type": "application/octet-stream", "content-length": String(object.size), "cache-control": "no-store" },
  });
}

/** Puts a map in place of an older one: how many bytes that added, or why it
 * didn't. The file itself says what is there, and is only replaced if it hasn't
 * changed since, so a quick map can't land on a better one sent just before. */
async function replace(env: VoiceMapsEnv, videoId: string, bytes: Uint8Array, version: number, listed: number, room: number) {
  for (let i = 0; i < TRIES; i++) {
    const there = await env.CLIPS.get(file(videoId), { range: { offset: 0, length: 4 } });
    const has = there ? new Uint8Array(await there.arrayBuffer())[3] - 0x30 : 0;
    // One as good that never got its row is sent again.
    if (has > version || (has === version && listed >= version)) return "already shared";
    const grows = bytes.length - (there?.size ?? 0);
    if (grows > room) return "no room";
    const onlyIf = new Headers(there ? { "if-match": there.httpEtag } : { "if-none-match": "*" });
    if (await env.CLIPS.put(file(videoId), bytes, { onlyIf, httpMetadata: { contentType: "application/octet-stream" } })) return grows;
  }
  return "busy";
}

// PUT /v1/voice/<video id>, the map as the body  ->  {kept, reason?}
// The first map of a song is kept, and only a newer version replaces it. A
// version above the quick model's is for developers to send.
async function write(env: VoiceMapsEnv, account: string, videoId: string, req: Request): Promise<Response> {
  if (Number(req.headers.get("content-length") ?? 0) > MAX_MAP) return refuse(413, "voice map too large");
  const day = new Date().toISOString().slice(0, 10);
  const held = await env.DB.prepare(
    `SELECT (SELECT version FROM voice_maps WHERE video_id = ?1) AS version,
            (SELECT n FROM voice_map_uploads WHERE account_id = ?2 AND day = ?3) AS today,
            (SELECT bytes FROM voice_map_space) AS total`,
  )
    .bind(videoId, account, day)
    .first();
  if ((held.today ?? 0) >= MAPS_PER_DAY) return refuse(429, "that's enough voice maps for today");
  const bytes = new Uint8Array(await req.arrayBuffer());
  if (bytes.length > MAX_MAP) return refuse(413, "voice map too large");
  const version = mapVersion(bytes);
  if (version === null) return refuse(400, "not a voice map");
  if (version > QUICK && !(await isDeveloper(env, account))) return refuse(403, "only for Tonearm's developers");
  const grows = await replace(env, videoId, bytes, version, held.version ?? 0, MAX_TOTAL - (held.total ?? 0));
  if (typeof grows === "string") return answer({ kept: false, reason: grows });
  await env.DB.batch([
    env.DB.prepare(
      `INSERT INTO voice_maps (video_id, version, account_id, updated, size) VALUES (?, ?, ?, ?, ?)
       ON CONFLICT (video_id) DO UPDATE SET version = excluded.version, account_id = excluded.account_id,
         updated = excluded.updated, size = excluded.size
       WHERE excluded.version >= voice_maps.version`,
    ).bind(videoId, version, account, Date.now(), bytes.length),
    env.DB.prepare("UPDATE voice_map_space SET bytes = bytes + ?").bind(grows),
    env.DB.prepare(
      "INSERT INTO voice_map_uploads (account_id, day, n) VALUES (?, ?, 1) ON CONFLICT (account_id, day) DO UPDATE SET n = n + 1",
    ).bind(account, day),
  ]);
  return answer({ kept: true });
}

// GET /v1/voice?limit=100  ->  {songs}, the ids that only have a quick map,
// the newest first. Developers only.
async function quick(env: VoiceMapsEnv, limit: number): Promise<Response> {
  const count = Math.min(Math.max(Math.trunc(limit) || MAX_LIST, 1), MAX_LIST);
  const { results } = await env.DB.prepare("SELECT video_id FROM voice_maps WHERE version = 1 ORDER BY updated DESC LIMIT ?").bind(count).all();
  return answer({ songs: results.map((r: any) => r.video_id) });
}

// POST /v1/voice/better {songs}  ->  {songs}, those of them with a better map.
// Developers only.
async function better(env: VoiceMapsEnv, req: Request): Promise<Response> {
  const asked = ((await req.json().catch(() => null)) as any)?.songs;
  if (!Array.isArray(asked) || asked.length > MAX_ASKED || !asked.every((id) => typeof id === "string" && /^[A-Za-z0-9_-]{6,20}$/.test(id))) {
    return refuse(400, "not a list of songs");
  }
  const { results } = await env.DB.prepare(
    "SELECT v.video_id FROM json_each(?) j CROSS JOIN voice_maps v ON v.video_id = j.value WHERE v.version > 1",
  ).bind(JSON.stringify(asked)).all();
  return answer({ songs: results.map((r: any) => r.video_id) });
}

export async function route(req: Request, env: VoiceMapsEnv, url: URL, account: string): Promise<Response | null> {
  const song = /^\/v1\/voice\/([A-Za-z0-9_-]{6,20})$/.exec(url.pathname);
  const listing = url.pathname === "/v1/voice" && req.method === "GET";
  const asking = url.pathname === "/v1/voice/better" && req.method === "POST";
  if (listing || asking) {
    if (!(await isDeveloper(env, account))) return refuse(403, "only for Tonearm's developers");
    return listing ? quick(env, Number(url.searchParams.get("limit"))) : better(env, req);
  }
  if (song && req.method === "GET") return read(env, song[1], Number(url.searchParams.get("above")) || 0);
  if (song && req.method === "PUT") return write(env, account, song[1], req);
  return null;
}
