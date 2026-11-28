-- Guided capture and preparation (#239, ADR 0053): a picture of a document is measured and
-- prepared (deskewed, cropped, contrast) when it is stored. The prepared copy is a file of its own
-- in the Belegablage; its SHA-256 (the content hash the reading port receives) and the measurements
-- of the quality gate are stored with the original file, in the same insert (the row stays
-- insert-only). Null for files stored before and for files that are not pictures.
alter table datei add column prepared_hash bytea check (length(prepared_hash) = 32), add column quality jsonb;
