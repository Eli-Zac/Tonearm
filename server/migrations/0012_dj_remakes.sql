-- How many times an account had its day's Tonearm DJ mixes made again, so
-- a remake can't be sent without end.
ALTER TABLE dj_mixes ADD COLUMN remade_day TEXT;
ALTER TABLE dj_mixes ADD COLUMN remakes INTEGER NOT NULL DEFAULT 0;
