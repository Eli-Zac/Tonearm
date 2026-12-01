-- Friends (docs/friends.md): profiles, friendships, what each account plays,
-- the Party each hosts, and Party invites and asks to join.

-- What friends see of an account. An account without a row has no username
-- and can't use Friends yet.
CREATE TABLE profiles (
  account_id TEXT PRIMARY KEY REFERENCES accounts(id) ON DELETE CASCADE,
  username TEXT NOT NULL UNIQUE,      -- lowercase
  display_name TEXT NOT NULL,
  picture BLOB,                       -- a small JPEG or WebP
  picture_type TEXT,
  picture_hash TEXT,                  -- for the picture's address, so caches refresh
  sharing INTEGER NOT NULL DEFAULT 1, -- 0: hidden from Friend activity
  private_until INTEGER,              -- ms; hidden until then
  username_changed INTEGER,           -- ms of the last change after the first pick
  created INTEGER NOT NULL
);

-- One row per pair of accounts, a < b. `requester` sent the request.
-- status: pending, accepted, or declined (kept a week so it can't be resent).
CREATE TABLE friends (
  a TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
  b TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
  requester TEXT NOT NULL,
  status TEXT NOT NULL,
  updated INTEGER NOT NULL,
  PRIMARY KEY (a, b)
);
CREATE INDEX friends_b ON friends(b);

-- Friend requests sent, for the daily limit (pruned as it is read).
CREATE TABLE friend_sends (
  account_id TEXT NOT NULL,
  at INTEGER NOT NULL
);
CREATE INDEX friend_sends_account ON friend_sends(account_id, at);

-- Each account's latest song, written by its Tonearm Connect hub.
CREATE TABLE activity (
  account_id TEXT PRIMARY KEY REFERENCES accounts(id) ON DELETE CASCADE,
  song TEXT NOT NULL,                 -- JSON: video_id, title, artists, art, duration_ms
  playing INTEGER NOT NULL,
  at INTEGER NOT NULL                 -- ms it started playing or stopped
);

-- The Party an account hosts, until it ends.
CREATE TABLE hosting (
  account_id TEXT PRIMARY KEY REFERENCES accounts(id) ON DELETE CASCADE,
  code TEXT NOT NULL,
  name TEXT NOT NULL,
  started INTEGER NOT NULL
);
CREATE INDEX hosting_code ON hosting(code);

-- Party invites (kind 'invite': host -> friend) and asks to join (kind
-- 'ask': friend -> host), until answered or 30 minutes old.
CREATE TABLE asks (
  id TEXT PRIMARY KEY,
  kind TEXT NOT NULL,
  from_account TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
  to_account TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
  code TEXT NOT NULL,
  created INTEGER NOT NULL
);
CREATE INDEX asks_to ON asks(to_account);
CREATE INDEX asks_from ON asks(from_account, created);
