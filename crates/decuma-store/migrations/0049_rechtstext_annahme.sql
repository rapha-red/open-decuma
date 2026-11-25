-- R1-04: an Account's acceptance of the installation's legal texts (terms, privacy notice, data
-- processing agreement), per text and version with the time. The texts themselves are links in
-- the configuration, never rows here. An acceptance is a fact: insert-only.
create table rechtstext_annahme (
  account_id uuid not null,
  art text not null check (art in ('agb', 'datenschutz', 'avv')),
  version text not null,
  angenommen_am timestamptz not null,
  primary key (account_id, art, version)
);
select decuma_account_table('rechtstext_annahme');
select decuma_insert_only('rechtstext_annahme');
