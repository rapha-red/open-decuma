-- Berater (D-282): a Zugriff and its invitation are of a team member or a Berater; a Berater
-- carries a self-declared Beruf that limits nothing and never the Freigabe.
alter table zugriff add column art text not null default 'teammitglied' check (art in ('teammitglied', 'berater'));
alter table zugriff add column beruf text;
alter table einladung add column art text not null default 'teammitglied' check (art in ('teammitglied', 'berater'));
alter table einladung add column beruf text;
-- Every reader of the stored rights sees no Freigabe for a Berater, not only the policy (audit).
alter table zugriff add constraint berater_ohne_freigabe
  check (art <> 'berater' or not coalesce((rechte->>'freigabe')::boolean, false));
alter table einladung add constraint berater_ohne_freigabe
  check (art <> 'berater' or not coalesce((rechte->>'freigabe')::boolean, false));

-- The Prüfvermerk of a Berater on a Meldung: voluntary, bound to the hash of the Meldungsstand it
-- reviewed, never a precondition of the Freigabe. A new one is a row of its own.
create table pruefvermerk (
  mandant_id uuid not null references mandant,
  id uuid primary key,
  meldung text not null,
  version int not null,
  hash bytea not null,
  umfang text not null check (umfang in ('ganz', 'umsatz', 'vorsteuer')),
  kommentar text,
  actor jsonb not null,
  account_id uuid not null,
  name text not null,
  beruf text,
  erstellt_am timestamptz not null
);
create index on pruefvermerk (mandant_id, meldung, erstellt_am);
select decuma_mandant_table('pruefvermerk');
select decuma_insert_only('pruefvermerk');
