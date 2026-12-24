-- The dashboard's Songs page counts the mixes and reports either way round a
-- song. The way out of it is indexed already; these are for the way in, so
-- a count never reads the whole table.
CREATE INDEX mix_library_into ON mix_library (to_id);
CREATE INDEX mix_reports_into ON mix_reports (to_id, status);
