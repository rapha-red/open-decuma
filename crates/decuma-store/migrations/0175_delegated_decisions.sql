-- Delegated decisions (ADR 0061): the class `decision` gets its row of the Freigaberichtlinie (the
-- column API-Schlüssel: runs or asks), and the Mandant's settings of what an API-Schlüssel decides
-- for the person: the amount above which a decision stays the person's, whether a Berichtigung of a
-- transmitted Meldung keeps its Freigabe, the list of major decisions, and the standing approval of the Voranmeldung with who gave
-- it and when. No row: the defaults (a limit of 1000.00 EUR gross, Berichtigung kept, no standing
-- approval). Every change is a Command of the Inhaber in the Command-Log.
alter table freigaberichtlinie drop constraint freigaberichtlinie_freigabeklasse_check;
alter table freigaberichtlinie add constraint freigaberichtlinie_freigabeklasse_check
  check (freigabeklasse in ('ledger_write', 'filing', 'money', 'external_communication', 'bulk_correction', 'submission', 'decision'));

create table delegation_setting (
  mandant_id uuid primary key references mandant,
  amount_limit numeric(15, 2) check (amount_limit >= 0),
  correction_keeps_release boolean not null,
  standing_approval_by uuid,
  standing_approval_at timestamptz,
  -- The Inhaber's changes to the list of major decisions (the Commands declared major in code):
  -- those taken off, those added. A Command declared major later is on the list.
  major_removed text[] not null default '{}',
  major_added text[] not null default '{}',
  changed_by uuid not null,
  changed_at timestamptz not null,
  check ((standing_approval_by is null) = (standing_approval_at is null))
);
select decuma_mandant_table('delegation_setting');
