-- Lessons for Auto (docs/automix-plan.md, step 3): each fix a developer
-- saves by hand and each one-tap rating after an Auto mix, with what Auto
-- offered for the pair. Read by improvement batches and the scoreboard.

CREATE TABLE mix_lessons (
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  account_id TEXT NOT NULL,
  kind TEXT NOT NULL,          -- fix | rating
  from_id TEXT NOT NULL,
  to_id TEXT NOT NULL,
  rating TEXT,                 -- good | early | late | beats, for a rating
  auto TEXT,                   -- what Auto offered: lengths weighed and the mix it plays (JSON)
  picked TEXT,                 -- a fix: the saved settings with exact song times (JSON)
  played TEXT,                 -- a rating: the mix heard, as a report keeps it (JSON)
  held_back INTEGER NOT NULL,  -- 1: in the held-back third, only ever scored
  platform TEXT,
  version TEXT,
  created INTEGER NOT NULL     -- ms
);
CREATE INDEX mix_lessons_created ON mix_lessons (created);
