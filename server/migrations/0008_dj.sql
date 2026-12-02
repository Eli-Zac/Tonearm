-- Tonearm DJ: the day's mood mixes, one set for the whole account. The
-- first of its devices to open Home on a new day makes them and sends
-- them here; the rest take these, so every device has the same mixes.
CREATE TABLE dj_mixes (
  account_id TEXT PRIMARY KEY REFERENCES accounts(id) ON DELETE CASCADE,
  day TEXT NOT NULL,          -- the maker's local date, "2026-12-03"
  data TEXT NOT NULL,         -- JSON, as the app writes it
  updated INTEGER NOT NULL    -- ms
);
