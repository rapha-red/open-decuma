-- The batch an entry ran in (ADR 0056), stored and hashed with the log entry when set
-- (docs/command-log-format.md), null otherwise.
alter table command_log add column batch_id uuid;
alter table account_command_log add column batch_id uuid;
create index command_log_batch on command_log (mandant_id, batch_id) where batch_id is not null;
