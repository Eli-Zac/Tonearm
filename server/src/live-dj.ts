// Who may use Tonearm DJ (docs/tonearm-dj.md). It picks its songs in the
// apps; they ask here before a set starts. LIVE_DJ_OPEN says what an account
// gets unless the dashboard's account page has set it otherwise.

export interface LiveDjEnv {
  DB: any; // D1Database
  /** "1": every account may, but those switched off. "0": only those switched on. */
  LIVE_DJ_OPEN?: string;
}

export async function allowed(env: LiveDjEnv, account: string): Promise<boolean> {
  const row = await env.DB.prepare("SELECT allowed FROM live_dj_access WHERE account_id = ?").bind(account).first();
  return row ? !!row.allowed : env.LIVE_DJ_OPEN === "1";
}

export async function setAllowed(env: LiveDjEnv, account: string, on: boolean, login: string): Promise<void> {
  await env.DB.prepare(
    `INSERT INTO live_dj_access (account_id, allowed, changed, changed_by) VALUES (?, ?, ?, ?)
     ON CONFLICT (account_id) DO UPDATE SET allowed = excluded.allowed, changed = excluded.changed, changed_by = excluded.changed_by`,
  ).bind(account, on ? 1 : 0, Date.now(), login).run();
}
