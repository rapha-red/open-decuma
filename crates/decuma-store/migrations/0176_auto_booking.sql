-- Automatic booking from a confidence (ADR 0062): the Mandant's switch "Automatisch buchen ab
-- Konfidenz" and the thresholds per question kind (a default, and per kind), set only by the
-- Inhaber with his second factor; who set it last and when. No row: off, so the Mandanten there
-- before stay off until their Inhaber switches it on; mandant.create writes the on row of a new
-- Mandant. The amount limit is the one of delegation_setting.
create table auto_booking_setting (
  mandant_id uuid primary key references mandant,
  enabled boolean not null,
  default_threshold double precision check (default_threshold > 0 and default_threshold <= 1),
  thresholds jsonb not null default '{}',
  changed_by uuid not null,
  changed_at timestamptz not null
);
select decuma_mandant_table('auto_booking_setting');
