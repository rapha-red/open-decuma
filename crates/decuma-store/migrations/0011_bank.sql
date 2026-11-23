-- Books 2, bank import: Bankkonto, mapping profile (Bankprofil), Bankumsatz. A bank file or an
-- API delivery is an Einlieferung kept as a Beleg; its lines are insert-only Bankumsätze. A
-- Bankkonto and a Bankprofil change through Commands (the Command-Log keeps every change).
-- Numbered after the highest migration on main; expect renumbering when Filing 1 lands first.

alter table einlieferung drop constraint einlieferung_kanal_check;
alter table einlieferung add constraint einlieferung_kanal_check check (kanal in ('app', 'api', 'datei_import'));

create table bankprofil (
  mandant_id uuid not null references mandant,
  id uuid primary key,
  name text not null,
  profil jsonb not null,
  geaendert_am timestamptz not null
);
select decuma_mandant_table('bankprofil');

-- `anfangssaldo` is the balance at the start of `eroeffnet_am`. `profil_id` is a row of
-- bankprofil or the example profile of the build (no row), hence no foreign key.
create table bankkonto (
  mandant_id uuid not null references mandant,
  id uuid primary key,
  betrieb_id uuid not null references betrieb,
  name text not null,
  iban text not null,
  konto text not null,
  anfangssaldo numeric(15, 2) not null,
  eroeffnet_am date not null,
  profil_id uuid,
  geschlossen_am date,
  angelegt_am timestamptz not null,
  geaendert_am timestamptz not null
);
create unique index bankkonto_iban_offen on bankkonto (mandant_id, iban) where geschlossen_am is null;
select decuma_mandant_table('bankkonto');

-- One line of a statement. `kennung` = SHA-256 over booking day, amount, reference text and the
-- rank among identical lines of that day: a known line is skipped, never stored twice.
create table bankumsatz (
  mandant_id uuid not null references mandant,
  id uuid primary key,
  bankkonto_id uuid not null references bankkonto,
  einlieferung_id uuid not null references einlieferung,
  beleg_id uuid not null references beleg,
  position int not null check (position > 0),
  buchungstag date not null,
  valuta date,
  betrag numeric(15, 2) not null,
  name text,
  iban text,
  verwendungszweck text not null,
  bankreferenz text,
  kennung bytea not null check (length(kennung) = 32),
  unique (bankkonto_id, kennung)
);
create index on bankumsatz (bankkonto_id, buchungstag);
select decuma_mandant_table('bankumsatz');
select decuma_insert_only('bankumsatz');
