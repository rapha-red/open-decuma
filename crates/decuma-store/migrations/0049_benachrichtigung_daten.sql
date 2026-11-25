-- Notifications keep what their text is built from, so the notification centre renders it in the
-- language of the reader; rows from before stay in the German text they were written in.
alter table benachrichtigung add column daten jsonb;
