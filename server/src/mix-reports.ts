// Mix reports (docs/mix-reports.md): listeners report a mix Tonearm made
// that sounded off; developers, set from the dashboard's account page,
// hear and correct it from the Windows build. The corrections teach Auto.
// Apps also send how many mixes they played each day, nothing about which,
// so the dashboard shows reports per 100 mixes per release.

export interface MixReportsEnv {
  DB: any; // D1Database
}

export interface MixSession {
  account_id: string;
  device_id: string;
}

export interface Client {
  platform: string;
  version: string;
}

const REPORTS_PER_DAY = 30;
const MAX_NOTE = 200;
const MAX_CHOICE = 4 * 1024;
const MAX_SETTINGS = 16 * 1024;
const KEEP_HANDLED_MS = 90 * 24 * 3_600_000;
const DAY_MS = 24 * 3_600_000;
export const REASONS = ["early", "late", "beats", "long", "short", "vocals", "bass", "volume", "other"];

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

export async function isDeveloper(env: MixReportsEnv, account: string): Promise<boolean> {
  return !!(await env.DB.prepare("SELECT 1 FROM developers WHERE account_id = ?").bind(account).first());
}

// POST /v1/mix-reports {from, to, reasons, note?, choice}  ->  {sent}
// One per account and pair: sending the same mix again replaces the
// earlier report and opens it again.
export async function report(s: MixSession, env: MixReportsEnv, input: any, client: Client | null): Promise<Response> {
  const from = videoId(input.from), to = videoId(input.to);
  if (!from || !to || from === to) return refuse(400, "bad songs");
  const reasons = Array.isArray(input.reasons) ? [...new Set(input.reasons.map(String))] : [];
  if (reasons.some((r) => !REASONS.includes(r))) return refuse(400, "unknown reason");
  const note = typeof input.note === "string" ? input.note.trim().slice(0, MAX_NOTE) : "";
  const choice = JSON.stringify(input.choice ?? {});
  if (choice.length > MAX_CHOICE || typeof input.choice !== "object") return refuse(400, "bad mix details");
  const now = Date.now();
  const today: any = await env.DB.prepare(
    "SELECT COUNT(*) AS n FROM mix_reports WHERE account_id = ? AND updated > ?",
  )
    .bind(s.account_id, now - DAY_MS)
    .first();
  if ((today?.n ?? 0) >= REPORTS_PER_DAY) return refuse(429, "that's enough reports for today");
  await env.DB.prepare(
    `INSERT INTO mix_reports (id, account_id, from_id, to_id, reasons, note, choice, platform, version, status, created, updated)
     VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, 'open', ?, ?)
     ON CONFLICT (account_id, from_id, to_id) DO UPDATE SET reasons = excluded.reasons, note = excluded.note,
       choice = excluded.choice, platform = excluded.platform, version = excluded.version,
       status = 'open', updated = excluded.updated, handled = NULL`,
  )
    .bind(crypto.randomUUID(), s.account_id, from, to, JSON.stringify(reasons), note || null, choice,
      client?.platform ?? null, client?.version ?? null, now, now)
    .run();
  return answer({ sent: true });
}

// POST /v1/mix-counts {day, mixes}  ->  {kept}
// The device's count for a day, per app version; a later count of the
// same day replaces it.
export async function count(s: MixSession, env: MixReportsEnv, input: any, client: Client | null): Promise<Response> {
  if (!client) return refuse(400, "which app?");
  const day = String(input.day ?? "");
  const mixes = Math.floor(Number(input.mixes));
  if (!/^\d{4}-\d{2}-\d{2}$/.test(day) || !(mixes >= 0 && mixes < 100_000)) return refuse(400, "bad count");
  const at = Date.parse(day + "T00:00:00Z");
  if (!(Math.abs(Date.now() - at) < 8 * DAY_MS)) return refuse(400, "day too far off");
  await env.DB.prepare(
    `INSERT INTO mix_counts (device_id, day, platform, version, mixes) VALUES (?, ?, ?, ?, ?)
     ON CONFLICT (device_id, day, version) DO UPDATE SET mixes = MAX(mixes, excluded.mixes)`,
  )
    .bind(s.device_id, day, client.platform, client.version, mixes)
    .run();
  return answer({ kept: true });
}

/** Open reports grouped by pair, most reported first, with every report's reasons and note. */
export async function openPairs(env: MixReportsEnv, status = "open", limit = 200, withEmail = false): Promise<any[]> {
  const rows: any[] = (
    await env.DB.prepare(
      `SELECT r.from_id, r.to_id, r.reasons, r.note, r.choice, r.platform, r.version, r.updated, r.account_id,
              p.username, p.display_name, p.picture_hash, a.email,
              COALESCE(f.title, json_extract(r.choice, '$.from_title')) AS from_title,
              COALESCE(f.artist, json_extract(r.choice, '$.from_artist')) AS from_artist,
              COALESCE(t.title, json_extract(r.choice, '$.to_title')) AS to_title,
              COALESCE(t.artist, json_extract(r.choice, '$.to_artist')) AS to_artist
         FROM mix_reports r
         LEFT JOIN profiles p ON p.account_id = r.account_id
         LEFT JOIN accounts a ON a.id = r.account_id
         LEFT JOIN admin_songs f ON f.video_id = r.from_id
         LEFT JOIN admin_songs t ON t.video_id = r.to_id
        WHERE r.status = ?
        ORDER BY r.updated DESC LIMIT 2000`,
    )
      .bind(status)
      .all()
  ).results ?? [];
  const pairs = new Map<string, any>();
  for (const r of rows) {
    const key = r.from_id + ">" + r.to_id;
    let pair = pairs.get(key);
    if (!pair) {
      pair = {
        from: r.from_id, to: r.to_id, from_title: r.from_title, from_artist: r.from_artist,
        to_title: r.to_title, to_artist: r.to_artist, reasons: {}, reports: [], latest: r.updated,
      };
      pairs.set(key, pair);
    }
    let reasons: string[] = [];
    try { reasons = JSON.parse(r.reasons); } catch {}
    for (const reason of reasons) pair.reasons[reason] = (pair.reasons[reason] ?? 0) + 1;
    let choice: any = null;
    try { choice = JSON.parse(r.choice); } catch {}
    pair.reports.push({
      account_id: r.account_id, username: r.username, display_name: r.display_name, picture_hash: r.picture_hash,
      email: withEmail ? r.email : undefined,
      reasons, note: r.note, choice, platform: r.platform, version: r.version, updated: r.updated,
    });
  }
  return [...pairs.values()]
    .sort((a, b) => b.reports.length - a.reports.length || b.latest - a.latest)
    .slice(0, limit);
}

// GET /v1/mix-reports  ->  {pairs}   (developers only)
export async function list(s: MixSession, env: MixReportsEnv): Promise<Response> {
  if (!(await isDeveloper(env, s.account_id))) return refuse(403, "developers only");
  return answer({ pairs: await openPairs(env) });
}

// GET /v1/mix-reports/corrections  ->  {corrections: [{from, to, settings, beats_wrong, at, reasons, notes}]}
// (developers only). Every correction kept, newest first, with the reasons
// and notes of the reports it settled while those are still kept: what
// /fix-mix tunes Auto from, from any device.
export async function corrections(s: MixSession, env: MixReportsEnv): Promise<Response> {
  if (!(await isDeveloper(env, s.account_id))) return refuse(403, "developers only");
  const rows: any[] = (
    await env.DB.prepare(
      `SELECT c.from_id, c.to_id, c.settings, c.beats_wrong, c.at,
              (SELECT json_group_array(r.reasons) FROM mix_reports r WHERE r.from_id = c.from_id AND r.to_id = c.to_id) AS reasons,
              (SELECT json_group_array(r.note) FROM mix_reports r WHERE r.from_id = c.from_id AND r.to_id = c.to_id AND r.note IS NOT NULL AND r.note != '') AS notes
       FROM mix_corrections c ORDER BY c.at DESC`,
    ).all()
  ).results ?? [];
  const parse = (text: string | null, fallback: any) => {
    try {
      return text ? JSON.parse(text) : fallback;
    } catch {
      return fallback;
    }
  };
  return answer({
    corrections: rows.map((r) => ({
      from: r.from_id,
      to: r.to_id,
      settings: parse(r.settings, null),
      beats_wrong: r.beats_wrong === 1,
      at: r.at,
      // Each report's reasons are a JSON list of their own: flattened.
      reasons: (parse(r.reasons, []) as string[]).flatMap((list) => parse(list, [])),
      notes: parse(r.notes, []),
    })),
  });
}

/** Marks a pair's open reports handled; a correction is kept for good. */
export async function settle(
  env: MixReportsEnv, from: string, to: string, status: "resolved" | "dismissed",
  correction: { settings: string | null; beats_wrong: boolean; account: string | null } | null,
): Promise<void> {
  const now = Date.now();
  const steps = [
    env.DB.prepare("UPDATE mix_reports SET status = ?, handled = ?, updated = ? WHERE from_id = ? AND to_id = ? AND status = 'open'")
      .bind(status, now, now, from, to),
  ];
  if (correction) {
    steps.push(
      env.DB.prepare(
        `INSERT INTO mix_corrections (from_id, to_id, settings, beats_wrong, account_id, at) VALUES (?, ?, ?, ?, ?, ?)
         ON CONFLICT (from_id, to_id) DO UPDATE SET settings = excluded.settings, beats_wrong = excluded.beats_wrong,
           account_id = excluded.account_id, at = excluded.at`,
      ).bind(from, to, correction.settings, correction.beats_wrong ? 1 : 0, correction.account, now),
    );
  }
  await env.DB.batch(steps);
}

// POST /v1/mix-reports/settle {from, to, status, settings?, beats_wrong?}  ->  {settled}   (developers only)
// Resolve with the saved mix's settings (the correction) or beats_wrong
// (the analysis was wrong, not the timing); or dismiss.
export async function settleFromApp(s: MixSession, env: MixReportsEnv, input: any): Promise<Response> {
  if (!(await isDeveloper(env, s.account_id))) return refuse(403, "developers only");
  const from = videoId(input.from), to = videoId(input.to);
  if (!from || !to) return refuse(400, "bad songs");
  if (input.status === "dismissed") {
    await settle(env, from, to, "dismissed", null);
    return answer({ settled: true });
  }
  if (input.status !== "resolved") return refuse(400, "resolved or dismissed");
  const settings = input.settings == null ? null : JSON.stringify(input.settings);
  if (settings && settings.length > MAX_SETTINGS) return refuse(400, "settings too large");
  const beatsWrong = input.beats_wrong === true;
  // Neither: fixed by a change to Auto itself, so nothing to keep.
  await settle(env, from, to, "resolved", settings || beatsWrong ? { settings, beats_wrong: beatsWrong, account: s.account_id } : null);
  return answer({ settled: true });
}

/** Reports per 100 mixes for each release, newest first, over the last `days`.
 *  Test builds ("0.35.0-test4") are left out. */
export async function perRelease(env: MixReportsEnv, days = 90): Promise<any[]> {
  const since = new Date(Date.now() - days * DAY_MS).toISOString().slice(0, 10);
  const mixes: any[] = (
    await env.DB.prepare("SELECT version, SUM(mixes) AS mixes FROM mix_counts WHERE day >= ? GROUP BY version")
      .bind(since)
      .all()
  ).results ?? [];
  const reports: any[] = (
    await env.DB.prepare("SELECT version, COUNT(*) AS reports FROM mix_reports WHERE created >= ? GROUP BY version")
      .bind(Date.parse(since + "T00:00:00Z"))
      .all()
  ).results ?? [];
  const byVersion = new Map<string, { version: string; mixes: number; reports: number }>();
  for (const m of mixes) byVersion.set(m.version, { version: m.version, mixes: m.mixes ?? 0, reports: 0 });
  for (const r of reports) {
    if (!r.version) continue;
    const row = byVersion.get(r.version) ?? { version: r.version, mixes: 0, reports: 0 };
    row.reports = r.reports;
    byVersion.set(r.version, row);
  }
  const parts = (v: string) => v.split(/[.+-]/).map((x) => Number(x) || 0);
  const released = (v: string) => /^\d+(\.\d+)*$/.test(v);
  return [...byVersion.values()].filter((row) => released(row.version)).sort((a, b) => {
    const x = parts(a.version), y = parts(b.version);
    for (let i = 0; i < Math.max(x.length, y.length); i++) if ((x[i] ?? 0) !== (y[i] ?? 0)) return (y[i] ?? 0) - (x[i] ?? 0);
    return 0;
  });
}

/** The daily sweep: handled reports past their 90 days, and mix counts past a year. */
export async function sweep(env: MixReportsEnv): Promise<void> {
  const now = Date.now();
  const yearAgo = new Date(now - 366 * DAY_MS).toISOString().slice(0, 10);
  await env.DB.batch([
    env.DB.prepare("DELETE FROM mix_reports WHERE status != 'open' AND handled < ?").bind(now - KEEP_HANDLED_MS),
    env.DB.prepare("DELETE FROM mix_counts WHERE day < ?").bind(yearAgo),
  ]);
}
