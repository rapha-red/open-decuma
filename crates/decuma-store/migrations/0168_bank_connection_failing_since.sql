-- Scheduler of the Bankzugang (ADR 0058): the first failed read since the last success, from which
-- three failed days are counted for the one notification.
alter table bank_connection add column failing_since timestamptz;
