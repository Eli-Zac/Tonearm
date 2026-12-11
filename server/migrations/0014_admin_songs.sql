-- The admin dashboard's names for analysed songs (src/admin.ts): the server
-- keeps songs by video id alone, so each one's title and artist is looked up
-- once (from a shared transition or DJ mix that names it, or YouTube's public
-- oEmbed) and kept here, with the tempo and key read from its analysis file.
CREATE TABLE admin_songs (
  video_id TEXT PRIMARY KEY,
  title TEXT,                  -- null until named, or when no name was found
  artist TEXT,
  named INTEGER NOT NULL DEFAULT 0,  -- ms of the last look (0: never)
  bpm REAL,
  song_key INTEGER,            -- 0-11 major, 12-23 minor, as the analysis has it
  info_version INTEGER         -- the analyser version bpm and key were read from
);
CREATE INDEX admin_songs_title ON admin_songs(title);
