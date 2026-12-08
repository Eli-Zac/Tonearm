-- Shared transitions (docs/transition-share.md): the recipe of each share,
-- whose MP3 is in the CLIPS bucket as <id>.mp3. Gone after 30 days.
CREATE TABLE transitions (
  id TEXT PRIMARY KEY,                 -- the link's /t/<id>
  account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
  recipe TEXT NOT NULL,                -- JSON: {out, in, plan, span, auto}
  created INTEGER NOT NULL,            -- ms
  expires INTEGER NOT NULL,            -- ms
  has_clip INTEGER NOT NULL DEFAULT 0  -- 1 once the MP3 is uploaded
);
CREATE INDEX transitions_by_account ON transitions(account_id, created);
CREATE INDEX transitions_by_expiry ON transitions(expires);
