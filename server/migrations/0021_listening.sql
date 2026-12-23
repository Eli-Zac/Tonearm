-- Listening stats (src/listening.ts): the weeks of plays each of an account's
-- devices sent. The plays themselves are in R2.
CREATE TABLE listening (
  account_id TEXT NOT NULL REFERENCES accounts(id),
  log TEXT NOT NULL,           -- one a device, named by it
  week INTEGER NOT NULL,       -- since 1970
  updated INTEGER NOT NULL,    -- ms, different for each change of an account
  PRIMARY KEY (account_id, log, week)
) WITHOUT ROWID;
CREATE INDEX listening_by_change ON listening (account_id, updated);

-- When an account last cleared its history: devices drop what is older.
CREATE TABLE listening_cleared (
  account_id TEXT PRIMARY KEY REFERENCES accounts(id),
  at INTEGER NOT NULL          -- ms
) WITHOUT ROWID;
