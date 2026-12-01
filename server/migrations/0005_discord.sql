-- An account's Discord link, for showing what it plays on Discord from the
-- server (src/discord.ts). The Discord sign-in only grants presence
-- (openid, sdk.social_layer_presence), not the rest of the Discord account.
CREATE TABLE discord_links (
  account_id TEXT PRIMARY KEY REFERENCES accounts(id) ON DELETE CASCADE,
  user_id TEXT NOT NULL,
  username TEXT NOT NULL,
  access_token TEXT NOT NULL,
  refresh_token TEXT NOT NULL,
  -- When the access token runs out (ms).
  expires INTEGER NOT NULL,
  created INTEGER NOT NULL,
  -- The status Discord shows now: its headless session's token, the device
  -- that set it, and when (ms). Discord drops a session after 20 minutes.
  session_token TEXT,
  session_device TEXT,
  session_at INTEGER
);

-- Sign-ins under way: the state sent to Discord (hashed), whose account it
-- is, and the PKCE verifier. Ten minutes each.
CREATE TABLE discord_pending (
  state_hash TEXT PRIMARY KEY,
  account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
  verifier TEXT NOT NULL,
  expires INTEGER NOT NULL
);
