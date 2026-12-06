-- Automatic booking from a confidence (ADR 0062): the Mandant's switch "Automatisch buchen ab
-- Konfidenz" and the thresholds per question kind (a default, and per kind), set only by the
-- Inhaber with his second factor; who set it last and when. No row: on, at the calibrated
-- thresholds (a Mandant created from now on). The amount limit is the one of delegation_setting.
create table auto_booking_setting (
  mandant_id uuid primary key references mandant,
  enabled boolean not null,
  default_threshold double precision check (default_threshold > 0 and default_threshold <= 1),
  thresholds jsonb not null default '{}',
  -- null: written by this migration, not by a person
  changed_by uuid,
  changed_at timestamptz not null
);

-- The Mandanten there before stay off until their Inhaber switches it on (before row security).
insert into auto_booking_setting (mandant_id, enabled, changed_at)
  select mandant_id, false, now() from mandant
  on conflict (mandant_id) do nothing;

select decuma_mandant_table('auto_booking_setting');
