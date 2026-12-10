-- The community's song analyses: one per song for every user, so a song
-- is only ever worked out once. The analysis itself is in R2 (CLIPS, at
-- analysis/<video id>.json); this keeps which analyzer made it and which
-- account sent it, only so bad data can be found and removed. Never shown.
CREATE TABLE community_analyses (
  video_id TEXT PRIMARY KEY,
  version INTEGER NOT NULL,   -- the analyzer's version
  account_id TEXT REFERENCES accounts(id) ON DELETE SET NULL,
  updated INTEGER NOT NULL,   -- ms
  size INTEGER NOT NULL       -- bytes of JSON in R2
);
-- For the daily limit, and for removing one account's uploads.
CREATE INDEX community_analyses_by_account ON community_analyses (account_id, updated);
