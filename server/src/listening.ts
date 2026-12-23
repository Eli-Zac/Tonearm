// Listening stats shared by an account's devices. Each device has a log of its
// own, kept in R2 as one file a week (listening/<account>/<log>/<week>.json);
// the listening table says which weeks there are and when each last changed.
// A device sends a week whole a few times a day at most, so a play is never a
// write of its own.

export interface ListeningEnv {
  DB: any; // D1Database
  CLIPS: any; // R2Bucket
}

const MAX_PART = 1024 * 1024; // a week of plays, as JSON
const MAX_PARTS = 5000; // per account: ten devices for ten years
const PARTS_PER_ANSWER = 20;

const answer = (body: unknown, status = 200) =>
  new Response(JSON.stringify(body), {
    status,
    headers: { "content-type": "application/json", "cache-control": "no-store" },
  });
const refuse = (status: number, error: string) => answer({ error }, status);

const file = (account: string, log: string, week: number) => `listening/${account}/${log}/${week}.json`;

// GET /v1/listening?since=<ms>&log=<the asker's own>
//   ->  {cleared, parts: [{log, week, updated, data}], more}
// The other devices' weeks changed after `since`, the oldest change first.
async function read(env: ListeningEnv, account: string, url: URL): Promise<Response> {
  const since = Number(url.searchParams.get("since")) || 0;
  const { results } = await env.DB.prepare(
    "SELECT log, week, updated FROM listening WHERE account_id = ? AND updated > ? ORDER BY updated LIMIT ?",
  )
    .bind(account, since, PARTS_PER_ANSWER)
    .all();
  const rows = results as { log: string; week: number; updated: number }[];
  const own = url.searchParams.get("log");
  const parts = await Promise.all(
    rows.map(async (row) => {
      const kept = row.log === own ? null : await env.CLIPS.get(file(account, row.log, row.week));
      return { ...row, data: kept ? await kept.json() : null };
    }),
  );
  const cleared = await env.DB.prepare("SELECT at FROM listening_cleared WHERE account_id = ?").bind(account).first();
  return answer({ cleared: cleared?.at ?? 0, parts, more: rows.length === PARTS_PER_ANSWER });
}

// PUT /v1/listening/<log>/<week> {songs, plays}  ->  {updated}
async function write(env: ListeningEnv, account: string, log: string, week: number, req: Request): Promise<Response> {
  if (Number(req.headers.get("content-length") ?? 0) > MAX_PART) return refuse(413, "too large");
  const text = await req.text();
  if (text.length > MAX_PART) return refuse(413, "too large");
  try {
    const part = JSON.parse(text);
    if (!Array.isArray(part.songs) || !Array.isArray(part.plays)) throw 0;
  } catch {
    return refuse(400, "send songs and plays");
  }
  const known = await env.DB.prepare("SELECT 1 FROM listening WHERE account_id = ? AND log = ? AND week = ?").bind(account, log, week).first();
  if (!known) {
    const held = await env.DB.prepare("SELECT COUNT(*) AS n FROM listening WHERE account_id = ?").bind(account).first();
    if (held.n >= MAX_PARTS) return refuse(413, "too much history");
  }
  await env.CLIPS.put(file(account, log, week), text, { httpMetadata: { contentType: "application/json" } });
  // Never the time of another change, so a reader's `since` can't pass one by.
  const row = await env.DB.prepare(
    `INSERT INTO listening (account_id, log, week, updated)
     VALUES (?1, ?2, ?3, MAX(?4, 1 + (SELECT COALESCE(MAX(updated), 0) FROM listening WHERE account_id = ?1)))
     ON CONFLICT (account_id, log, week) DO UPDATE SET updated = excluded.updated
     RETURNING updated`,
  )
    .bind(account, log, week, Date.now())
    .first();
  return answer({ updated: row.updated });
}

// DELETE /v1/listening  ->  {cleared}
// Every device's plays; each drops its own copy when it next reads.
async function clear(env: ListeningEnv, account: string): Promise<Response> {
  const now = Date.now();
  await env.DB.batch([
    env.DB.prepare("INSERT INTO listening_cleared (account_id, at) VALUES (?, ?) ON CONFLICT (account_id) DO UPDATE SET at = excluded.at").bind(account, now),
    env.DB.prepare("DELETE FROM listening WHERE account_id = ?").bind(account),
  ]);
  for (;;) {
    const page = await env.CLIPS.list({ prefix: `listening/${account}/`, limit: 1000 });
    if (page.objects.length) await env.CLIPS.delete(page.objects.map((o: { key: string }) => o.key));
    if (!page.truncated) break;
  }
  return answer({ cleared: now });
}

export async function route(req: Request, env: ListeningEnv, url: URL, account: string): Promise<Response | null> {
  if (url.pathname === "/v1/listening") {
    if (req.method === "GET") return read(env, account, url);
    if (req.method === "DELETE") return clear(env, account);
  }
  const part = /^\/v1\/listening\/([0-9a-f]{16})\/(\d{1,5})$/.exec(url.pathname);
  if (part && req.method === "PUT") return write(env, account, part[1], Number(part[2]), req);
  return null;
}
