// Voice maps (docs/voice-maps.md): where the singing is in a song, worked out
// once by a computer and read by every device that turns it down. The map is
// in R2 at voice/<video id>; voice_maps keeps its version, size and sender.
// The model that finds the singing is in R2 too, at models/<name>.

export interface VoiceMapsEnv {
  DB: any; // D1Database
  CLIPS: any; // R2Bucket
}

const MAX_MAP = 4 * 1024 * 1024; // about 25 minutes of a song
const MAX_PIECES = 200;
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

// GET /v1/voice/<video id>  ->  the map
async function read(env: VoiceMapsEnv, videoId: string): Promise<Response> {
  const object = await env.CLIPS.get(file(videoId));
  if (!object) return refuse(404, "no voice map yet");
  return new Response(object.body, {
    headers: { "content-type": "application/octet-stream", "content-length": String(object.size), "cache-control": "no-store" },
  });
}

// PUT /v1/voice/<video id>, the map as the body  ->  {kept, reason?}
// The first map of a song is kept, and only a newer version replaces it.
async function write(env: VoiceMapsEnv, account: string, videoId: string, req: Request): Promise<Response> {
  if (Number(req.headers.get("content-length") ?? 0) > MAX_MAP) return refuse(413, "voice map too large");
  const day = new Date().toISOString().slice(0, 10);
  const held = await env.DB.prepare(
    `SELECT (SELECT version FROM voice_maps WHERE video_id = ?1) AS version,
            (SELECT size FROM voice_maps WHERE video_id = ?1) AS size,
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
  if ((held.version ?? 0) >= version) return answer({ kept: false, reason: "already shared" });
  const grows = bytes.length - (held.size ?? 0);
  if ((held.total ?? 0) + grows > MAX_TOTAL) return answer({ kept: false, reason: "no room" });
  await env.CLIPS.put(file(videoId), bytes, { httpMetadata: { contentType: "application/octet-stream" } });
  await env.DB.batch([
    env.DB.prepare(
      `INSERT INTO voice_maps (video_id, version, account_id, updated, size) VALUES (?, ?, ?, ?, ?)
       ON CONFLICT (video_id) DO UPDATE SET version = excluded.version, account_id = excluded.account_id,
         updated = excluded.updated, size = excluded.size`,
    ).bind(videoId, version, account, Date.now(), bytes.length),
    env.DB.prepare("UPDATE voice_map_space SET bytes = bytes + ?").bind(grows),
    env.DB.prepare(
      "INSERT INTO voice_map_uploads (account_id, day, n) VALUES (?, ?, 1) ON CONFLICT (account_id, day) DO UPDATE SET n = n + 1",
    ).bind(account, day),
  ]);
  return answer({ kept: true });
}

export async function route(req: Request, env: VoiceMapsEnv, url: URL, account: string): Promise<Response | null> {
  const song = /^\/v1\/voice\/([A-Za-z0-9_-]{6,20})$/.exec(url.pathname);
  if (song && req.method === "GET") return read(env, song[1]);
  if (song && req.method === "PUT") return write(env, account, song[1], req);
  return null;
}
