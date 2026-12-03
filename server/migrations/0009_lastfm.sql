-- Last.fm stats on profiles (docs/friends.md): the Last.fm username a
-- device linked, and whether friends may see the stats. The apps read the
-- stats from Last.fm themselves; the server only passes the name on.
ALTER TABLE profiles ADD COLUMN lastfm_user TEXT;            -- as Last.fm spells it
ALTER TABLE profiles ADD COLUMN show_lastfm INTEGER NOT NULL DEFAULT 0; -- 1: friends see the stats
