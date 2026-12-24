-- AI assistants through the cloud (docs/assistants-cloud.md): an assistant
-- such as Claude signs in to an account with OAuth and calls /mcp.

-- Clients that registered themselves (OAuth dynamic client registration).
-- Clients named by a URL (client ID metadata documents) aren't kept.
CREATE TABLE assistant_clients (
  id TEXT PRIMARY KEY,
  name TEXT NOT NULL,
  redirect_uris TEXT NOT NULL,   -- JSON array
  created INTEGER NOT NULL       -- ms
);

-- One per account and connected assistant: Disconnect deletes it, and its
-- tokens with it.
CREATE TABLE assistant_grants (
  id TEXT PRIMARY KEY,
  account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
  client_id TEXT NOT NULL,
  client_name TEXT NOT NULL,
  created INTEGER NOT NULL,      -- ms
  last_used INTEGER NOT NULL     -- ms, written at most hourly
);
CREATE INDEX assistant_grants_account ON assistant_grants(account_id);

-- Access and refresh tokens, by their SHA-256. Read once per call.
CREATE TABLE assistant_tokens (
  token_hash TEXT PRIMARY KEY,
  grant_id TEXT NOT NULL REFERENCES assistant_grants(id) ON DELETE CASCADE,
  kind TEXT NOT NULL,            -- 'access' or 'refresh'
  expires INTEGER NOT NULL       -- ms
);
CREATE INDEX assistant_tokens_grant ON assistant_tokens(grant_id);

-- Authorization codes, between the sign-in page and the token request.
CREATE TABLE assistant_codes (
  code_hash TEXT PRIMARY KEY,
  account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
  client_id TEXT NOT NULL,
  client_name TEXT NOT NULL,
  redirect_uri TEXT NOT NULL,
  challenge TEXT NOT NULL,       -- PKCE S256
  expires INTEGER NOT NULL       -- ms
);
