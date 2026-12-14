// Lessons for Auto (docs/automix-plan.md, step 3): each fix a developer
// saves by hand and each one-tap rating after an Auto mix, sent with what
// Auto offered for the pair. Developers only, so a changed app can't teach
// Auto. Improvement batches read them back with `list`.

import { Client, isDeveloper, MixReportsEnv, MixSession } from "./mix-reports";

const KINDS = ["fix", "rating"];
const RATINGS = ["good", "early", "late", "beats"];
const MAX_JSON = 16 * 1024;
const PER_DAY = 500;
const DAY_MS = 24 * 60 * 60 * 1000;
const PAGE = 500;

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

/** JSON text of an object no larger than MAX_JSON; null when absent; false when bad. */
const jsonOf = (value: unknown): string | null | false => {
  if (value === undefined || value === null) return null;
  if (typeof value !== "object") return false;
  const text = JSON.stringify(value);
  return text.length <= MAX_JSON ? text : false;
};

// POST /v1/mix-lessons {kind, from, to, held_back, auto, picked?, rating?, played?}  ->  {kept}
export async function keep(s: MixSession, env: MixReportsEnv, input: any, client: Client | null): Promise<Response> {
  if (!(await isDeveloper(env, s.account_id))) return refuse(403, "developers only");
  const kind = String(input.kind ?? "");
  if (!KINDS.includes(kind)) return refuse(400, "unknown kind");
  const from = videoId(input.from), to = videoId(input.to);
  if (!from || !to || from === to) return refuse(400, "bad songs");
  const rating = kind === "rating" ? String(input.rating ?? "") : null;
  if (rating !== null && !RATINGS.includes(rating)) return refuse(400, "unknown rating");
  const [auto, picked, played] = [jsonOf(input.auto), jsonOf(input.picked), jsonOf(input.played)];
  if (auto === false || picked === false || played === false) return refuse(400, "bad mix details");
  if (kind === "fix" && !picked) return refuse(400, "a fix needs its mix");
  const now = Date.now();
  const today: any = await env.DB.prepare("SELECT COUNT(*) AS n FROM mix_lessons WHERE account_id = ? AND created > ?")
    .bind(s.account_id, now - DAY_MS)
    .first();
  if ((today?.n ?? 0) >= PER_DAY) return refuse(429, "that's enough for today");
  await env.DB.prepare(
    `INSERT INTO mix_lessons (account_id, kind, from_id, to_id, rating, auto, picked, played, held_back, platform, version, created)
     VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)`,
  )
    .bind(s.account_id, kind, from, to, rating, auto, picked, played, input.held_back ? 1 : 0,
      client?.platform ?? null, client?.version ?? null, now)
    .run();
  return answer({ kept: true });
}

// GET /v1/mix-lessons?after=<id>  ->  {lessons: [...], next}   (developers only)
// Oldest first, a page at a time, for improvement batches.
export async function list(s: MixSession, env: MixReportsEnv, url: URL): Promise<Response> {
  if (!(await isDeveloper(env, s.account_id))) return refuse(403, "developers only");
  const after = Math.max(0, Number(url.searchParams.get("after")) || 0);
  const { results } = await env.DB.prepare(`SELECT * FROM mix_lessons WHERE id > ? ORDER BY id LIMIT ${PAGE}`).bind(after).all();
  const parse = (text: unknown) => (typeof text === "string" ? JSON.parse(text) : null);
  const lessons = (results as any[]).map((r) => ({
    id: r.id,
    kind: r.kind,
    from: r.from_id,
    to: r.to_id,
    rating: r.rating,
    auto: parse(r.auto),
    picked: parse(r.picked),
    played: parse(r.played),
    held_back: !!r.held_back,
    platform: r.platform,
    version: r.version,
    created: r.created,
  }));
  return answer({ lessons, next: lessons.length === PAGE ? lessons[lessons.length - 1].id : null });
}
