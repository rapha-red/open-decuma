-- The batch an entry ran in (ADR 0056), stored and hashed with the log entry when set
-- (https://decuma.de/en/docs/developers/architecture#command-log-format-version-1), null otherwise.
alter table command_log add column batch_id uuid;
alter table account_command_log add column batch_id uuid;
create index command_log_batch on command_log (mandant_id, batch_id) where batch_id is not null;
