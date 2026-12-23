-- Voice maps (src/voice-maps.ts): one per song for every user. The map is in
-- R2 (CLIPS, at voice/<video id>). The account is kept only so bad maps can be
-- found and removed. Never shown.
CREATE TABLE voice_maps (
  video_id TEXT PRIMARY KEY,
  version INTEGER NOT NULL,
  account_id TEXT REFERENCES accounts(id) ON DELETE SET NULL,
  updated INTEGER NOT NULL,   -- ms
  size INTEGER NOT NULL       -- bytes in R2
) WITHOUT ROWID;
CREATE INDEX voice_maps_by_account ON voice_maps (account_id, updated);

-- For the daily limit.
CREATE TABLE voice_map_uploads (
  account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
  day TEXT NOT NULL,          -- UTC, 2026-12-23
  n INTEGER NOT NULL,
  PRIMARY KEY (account_id, day)
) WITHOUT ROWID;

-- What all of them take up, in one row, so an upload never adds them up.
CREATE TABLE voice_map_space (bytes INTEGER NOT NULL);
INSERT INTO voice_map_space (bytes) VALUES (0);
