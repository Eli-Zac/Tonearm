-- Mix reports (docs/mix-reports.md): listeners report a mix that sounded
-- off; developers hear it and correct it; the corrections teach Auto.

-- Accounts that see everyone's reports and the review tools, set from the
-- developer dashboard's account page.
CREATE TABLE developers (
  account_id TEXT PRIMARY KEY REFERENCES accounts(id) ON DELETE CASCADE,
  added INTEGER NOT NULL,      -- ms
  added_by TEXT NOT NULL       -- the dashboard's GitHub login
);

-- One per account and pair: reporting the same mix again updates it.
CREATE TABLE mix_reports (
  id TEXT PRIMARY KEY,
  account_id TEXT REFERENCES accounts(id) ON DELETE CASCADE,
  from_id TEXT NOT NULL,
  to_id TEXT NOT NULL,
  reasons TEXT NOT NULL,       -- JSON list of reason keys
  note TEXT,                   -- the Other line, at most 200 characters
  choice TEXT NOT NULL,        -- JSON: what Tonearm chose for the mix
  platform TEXT,
  version TEXT,
  status TEXT NOT NULL DEFAULT 'open',   -- open, resolved, dismissed
  created INTEGER NOT NULL,    -- ms, first sent
  updated INTEGER NOT NULL,    -- ms, last sent or handled
  handled INTEGER,             -- ms, resolved or dismissed
  UNIQUE (account_id, from_id, to_id)
);
CREATE INDEX mix_reports_pair ON mix_reports (from_id, to_id);
CREATE INDEX mix_reports_status ON mix_reports (status, updated);
CREATE INDEX mix_reports_account ON mix_reports (account_id, created);

-- A developer's correction of a reported pair, kept for good: the
-- examples Auto is tuned from.
CREATE TABLE mix_corrections (
  from_id TEXT NOT NULL,
  to_id TEXT NOT NULL,
  settings TEXT,               -- the saved mix's settings JSON; null when only the beats were wrong
  beats_wrong INTEGER NOT NULL DEFAULT 0,
  account_id TEXT,             -- the developer
  at INTEGER NOT NULL,         -- ms
  PRIMARY KEY (from_id, to_id)
);

-- How many mixes each device played each day, per app version: nothing
-- about which songs. For reports per 100 mixes by release.
CREATE TABLE mix_counts (
  device_id TEXT NOT NULL,
  day TEXT NOT NULL,           -- YYYY-MM-DD, UTC
  platform TEXT NOT NULL,
  version TEXT NOT NULL,
  mixes INTEGER NOT NULL,
  PRIMARY KEY (device_id, day, version)
);
CREATE INDEX mix_counts_day ON mix_counts (day);
