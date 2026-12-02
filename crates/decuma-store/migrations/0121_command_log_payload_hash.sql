-- Idempotency: SHA-256 of the idempotency key and the unredacted payload (RFC 8785), set only on an
-- entry with a key, so a repeat with another secret field is a conflict and not a replay of the
-- first result. Not part of the hashed entry (https://decuma.de/en/docs/developers/architecture#command-log-format-version-1).
alter table command_log add column payload_hash bytea;
alter table account_command_log add column payload_hash bytea;
