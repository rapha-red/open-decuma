-- The German text of a refused attempt next to the English one, so the history of a Regel reads
-- in the language of the request (regel.verlauf). Earlier rows keep only the English text.
alter table command_attempt add column message_de text;
alter table account_command_attempt add column message_de text;
