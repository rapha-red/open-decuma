-- E-mail of a notification is off by default except for a Frist and for the confirmation of a
-- transmission: `an` holds the channels a person switched on. Existing rows switched nothing on.
alter table benachrichtigung_einstellung add column an jsonb not null default '[]';
