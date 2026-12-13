-- The correction library (docs/automix-plan.md, step 2): mixes developers
-- saved and shared, played for everyone who hasn't saved their own mix for
-- that pair. Sent with the analyses an app asks for, by the old song.

CREATE TABLE mix_library (
  from_id TEXT NOT NULL,
  to_id TEXT NOT NULL,
  settings TEXT NOT NULL,      -- the saved mix's settings JSON, with its exact song times
  account_id TEXT,             -- the developer who shared it
  shared INTEGER NOT NULL,     -- ms
  PRIMARY KEY (from_id, to_id)
);
