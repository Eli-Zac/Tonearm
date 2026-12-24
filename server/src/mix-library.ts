// The correction library (docs/automix-plan.md, step 2): developers' saved
// mixes, played for everyone who hasn't saved their own for that pair. Only
// developer accounts (the developers table) add to it, so a changed app
// can't. Apps get the library's mixes with the analyses they already ask
// for (`forSongs`), so it costs no request of its own.

import { isDeveloper, MixReportsEnv, MixSession } from "./mix-reports";

const MAX_SETTINGS = 16 * 1024;

const answer = (body: unknown, status = 200) =>
  new Response(JSON.stringify(body), {
    status,
    headers: { "content-type": "application/json", "cache-control": "no-store" },
  });
const refuse = (status: number, error: string) => answer({ error }, status);

const videoId = (value: unknown): string | null => {
  const id = String(value ?? "");
  return /^[A-Za-z0-9_-]{6,20}$/.test(id) ? id : null;
};

// PUT /v1/mix-library {from, to, settings}  ->  {shared}   (developers only)
// Shares a saved mix, or replaces the one shared for that pair.
export async function share(s: MixSession, env: MixReportsEnv, input: any): Promise<Response> {
  if (!(await isDeveloper(env, s.account_id))) return refuse(403, "developers only");
  const from = videoId(input.from), to = videoId(input.to);
  if (!from || !to || from === to) return refuse(400, "bad songs");
  if (!input.settings || typeof input.settings !== "object") return refuse(400, "bad settings");
  const settings = JSON.stringify(input.settings);
  if (settings.length > MAX_SETTINGS) return refuse(400, "settings too large");
  await env.DB.prepare(
    `INSERT INTO mix_library (from_id, to_id, settings, account_id, shared) VALUES (?, ?, ?, ?, ?)
     ON CONFLICT (from_id, to_id) DO UPDATE SET settings = excluded.settings, account_id = excluded.account_id, shared = excluded.shared`,
  )
    .bind(from, to, settings, s.account_id, Date.now())
    .run();
  return answer({ shared: true });
}

// DELETE /v1/mix-library {from, to}  ->  {removed}   (developers only)
export async function unshare(s: MixSession, env: MixReportsEnv, input: any): Promise<Response> {
  if (!(await isDeveloper(env, s.account_id))) return refuse(403, "developers only");
  const from = videoId(input.from), to = videoId(input.to);
  if (!from || !to) return refuse(400, "bad songs");
  await env.DB.prepare("DELETE FROM mix_library WHERE from_id = ? AND to_id = ?").bind(from, to).run();
  return answer({ removed: true });
}

// GET /v1/mix-library  ->  {mixes: [{from, to, shared}]}   (developers only)
// What is shared, newest first, for the app to show which saved mixes are in.
export async function list(s: MixSession, env: MixReportsEnv): Promise<Response> {
  if (!(await isDeveloper(env, s.account_id))) return refuse(403, "developers only");
  const { results } = await env.DB.prepare("SELECT from_id, to_id, shared FROM mix_library ORDER BY shared DESC LIMIT 2000").all();
  return answer({ mixes: (results as any[]).map((r) => ({ from: r.from_id, to: r.to_id, shared: r.shared })) });
}

// GET /v1/mix-library/for?ids=a,b,c  ->  {mixes: [{from, to, settings}]}
// The library's mixes out of songs coming up, for any signed-in app.
export async function forRequest(env: MixReportsEnv, url: URL): Promise<Response> {
  const ids = [...new Set((url.searchParams.get("ids") ?? "").split(",").filter(Boolean))];
  if (ids.length > 50) return refuse(413, "too many songs at once");
  if (ids.some((id) => !videoId(id))) return refuse(400, "bad songs");
  return answer({ mixes: await forSongs(env, ids) });
}

/** The library's mixes out of any of `ids`, for the analyses answer. Reads
 *  only the rows found, through the table's key. */
export async function forSongs(env: MixReportsEnv, ids: string[]): Promise<{ from: string; to: string; settings: string }[]> {
  if (!ids.length) return [];
  const marks = ids.map(() => "?").join(",");
  const { results } = await env.DB.prepare(`SELECT from_id, to_id, settings FROM mix_library WHERE from_id IN (${marks})`)
    .bind(...ids)
    .all();
  return (results as any[]).map((r) => ({ from: r.from_id, to: r.to_id, settings: r.settings }));
}
