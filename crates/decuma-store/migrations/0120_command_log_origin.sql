-- The origin a caller sets on a call (an automation, an integration): {kind, id, display_name},
-- stored and hashed with the log entry when set (https://decuma.de/en/docs/developers/architecture#command-log-format-version-1), null otherwise.
alter table command_log add column origin jsonb;
alter table account_command_log add column origin jsonb;
