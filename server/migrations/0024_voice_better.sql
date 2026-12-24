-- The songs whose voice map is only the quick model's, newest first: the
-- Voice maps page's list (src/voice-maps.ts). They leave the index as they
-- get the better one.
CREATE INDEX voice_maps_quick ON voice_maps (updated DESC) WHERE version = 1;
