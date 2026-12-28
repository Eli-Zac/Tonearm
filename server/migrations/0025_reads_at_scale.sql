-- Each clean-up below read its whole table, on every sign-in code, friend
-- request, friends list and pairing code; the settings sync read every
-- setting to find none changed.
CREATE INDEX code_sends_at ON code_sends(at);
CREATE INDEX friend_sends_at ON friend_sends(at);
CREATE INDEX asks_created ON asks(created);
CREATE INDEX pair_codes_expires ON pair_codes(expires);
CREATE INDEX settings_updated ON settings(account_id, updated);
