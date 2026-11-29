-- The rows of the Freigaberichtlinie a person of the Mandant wrote (approval_policy.set,
-- approval_policy.set_cell), told from the shipped default mandant.create seeds: a caller that
-- treats a cell the Mandant set differently from the default reads the mark.
alter table freigaberichtlinie add column own boolean not null default false;

-- The rows there now: every row that is not exactly a row of the shipped default is the
-- Mandant's own. The owner reads every Mandant's rows here only without forced row-level security.
alter table freigaberichtlinie no force row level security;
update freigaberichtlinie f set own = true
 where f.actor_id is not null or f.bedingung is not null
    or (f.actor_kind, f.freigabeklasse, f.entscheidung) not in (values
      ('api_schluessel', 'ledger_write', 'allow'), ('api_schluessel', 'filing', 'allow'),
      ('api_schluessel', 'money', 'allow'), ('api_schluessel', 'external_communication', 'ask'),
      ('regel', 'ledger_write', 'allow'), ('regel', 'filing', 'ask'), ('regel', 'money', 'ask'),
      ('regel', 'external_communication', 'ask'), ('agent', 'ledger_write', 'ask'),
      ('agent', 'filing', 'ask'), ('agent', 'money', 'ask'), ('agent', 'external_communication', 'ask'));
alter table freigaberichtlinie force row level security;
