-- The admin dashboard (src/admin.ts).

-- What each device runs, from the x-tonearm-client header its app sends:
-- "windows", "mac" or "android", and the app's version.
ALTER TABLE devices ADD COLUMN platform TEXT NOT NULL DEFAULT '';
ALTER TABLE devices ADD COLUMN version TEXT NOT NULL DEFAULT '';

-- The day's totals, saved by the daily cron, so charts go back in time.
CREATE TABLE daily_stats (
  day TEXT PRIMARY KEY, -- YYYY-MM-DD (UTC)
  data TEXT NOT NULL    -- JSON
);

-- Errors the server hit and requests it turned away for going too fast,
-- kept 30 days.
CREATE TABLE server_events (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  at INTEGER NOT NULL,
  kind TEXT NOT NULL, -- 'error' or 'limit'
  path TEXT NOT NULL,
  status INTEGER NOT NULL,
  message TEXT NOT NULL
);
CREATE INDEX server_events_at ON server_events(at);

-- Signed-in admin browsers. Only the SHA-256 of each cookie is kept.
CREATE TABLE admin_sessions (
  token_hash TEXT PRIMARY KEY,
  github_id INTEGER NOT NULL,
  login TEXT NOT NULL,
  expires INTEGER NOT NULL
);
