-- SECURITY DEFINER functions set an explicit search_path ending in pg_temp.
alter function decuma_delete(text, uuid, text, timestamptz) set search_path = pg_catalog, public, pg_temp;
alter function decuma_mandant_verzeichnis() set search_path = pg_catalog, public, pg_temp;
