-- App 1: the language and the confirmed address of an Account, links sent by e-mail, and the
-- recovery codes of the second factor.

alter table account
  add column sprache text check (sprache in ('de', 'en')),
  add column email_bestaetigt_am timestamptz;

-- A link sent by e-mail: confirmation of the address or a password reset. Only the SHA-256 of
-- its secret is stored; a link works once and until gueltig_bis (instance clock).
create table email_link (
  account_id uuid not null,
  id uuid primary key,
  art text not null check (art in ('bestaetigung', 'passwort')),
  token_hash bytea not null,
  angefordert_am timestamptz not null,
  gueltig_bis timestamptz not null,
  eingeloest_am timestamptz
);
create index on email_link (account_id, art, angefordert_am);
select decuma_account_table('email_link');

-- Recovery codes of the second factor: SHA-256 only; a used code keeps its row.
create table wiederherstellungscode (
  account_id uuid not null,
  code_hash bytea not null,
  erzeugt_am timestamptz not null,
  verwendet_am timestamptz,
  primary key (account_id, code_hash)
);
select decuma_account_table('wiederherstellungscode');
