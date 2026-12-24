-- Tonearm DJ (docs/tonearm-dj.md) per account: a row where the dashboard set
-- whether it may be used, whatever LIVE_DJ_OPEN gives everyone else.
CREATE TABLE live_dj_access (
  account_id TEXT PRIMARY KEY REFERENCES accounts(id),
  allowed INTEGER NOT NULL,    -- 1 or 0
  changed INTEGER NOT NULL,    -- ms
  changed_by TEXT NOT NULL     -- the GitHub login that set it
);
