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
-- An Agent cell a person set says what the default says when it was set to "fragt nach": the
-- Command-Log tells it (approval_policy.set_cell on the agent column for that class, or the whole
-- policy replaced with approval_policy.set; the names before the English names of 2026-11-26
-- too). Such a row is the Mandant's own, a narrowing.
alter table command_log no force row level security;
update freigaberichtlinie f set own = true
 where f.actor_kind = 'agent' and not f.own
   and exists (select 1 from command_log c where c.mandant_id = f.mandant_id
     and (c.command in ('approval_policy.set', 'freigaberichtlinie.setzen')
       or (c.command in ('approval_policy.set_cell', 'freigaberichtlinie.zelle_setzen')
           and coalesce(c.payload->>'column', c.payload->>'spalte') = 'agent'
           and coalesce(c.payload->>'approval_class', c.payload->>'freigabeklasse') = f.freigabeklasse)));
alter table command_log force row level security;
alter table freigaberichtlinie force row level security;
