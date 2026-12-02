-- Song analyses an account's devices share: a computer with the neural
-- network for bar starts uploads what it works out, and the phone, which
-- has no network, takes it instead of its own rougher analysis.
CREATE TABLE analyses (
  account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
  video_id TEXT NOT NULL,
  version INTEGER NOT NULL,   -- the analyzer's version
  data TEXT NOT NULL,         -- JSON, as the app writes it
  updated INTEGER NOT NULL,   -- ms
  PRIMARY KEY (account_id, video_id)
);
