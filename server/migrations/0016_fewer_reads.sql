-- D1's free plan counts rows read, so lookups read only the rows they need.

-- The older per-account analyses, looked up by song when the community has
-- none: without this every lookup read the whole table.
CREATE INDEX analyses_by_video ON analyses (video_id, version);

-- The dashboard's song list, newest first, a page at a time.
CREATE INDEX community_analyses_by_updated ON community_analyses (updated);

-- Each account's shared analyses per UTC day, for the daily cap: one row
-- read per upload rather than counting the day's uploads each time.
CREATE TABLE analysis_uploads (
  account_id TEXT NOT NULL,
  day TEXT NOT NULL,            -- YYYY-MM-DD, UTC
  n INTEGER NOT NULL,
  PRIMARY KEY (account_id, day)
);
