-- Fixkosten (Books 4, #124; kb buchfuehrung/dauerschuldverhaeltnis-vertrag-als-beleg.md): a
-- recurring expense from a contract, the contract as the Beleg of the whole series. The run never
-- books: it records the expected expense; a payment, the Beleg of the month or the confirmation of
-- the Teilleistung completes it once.
create table fixkosten (
  mandant_id uuid not null references mandant,
  id uuid primary key,
  betrieb_id uuid not null references betrieb,
  lieferant_id uuid not null references geschaeftspartner,
  kategorie text not null,
  intervall text not null check (intervall in ('monat', 'quartal', 'jahr')),
  erster_termin date not null,
  ende date check (ende >= erster_termin),
  vertrag_beleg_id uuid not null references beleg,
  vertragsdatum date not null,
  -- The answer to "Nennt der Vertrag für jede Rate den Monat oder Zeitraum, für den sie gilt?";
  -- null while unanswered (the Vorsteuer of an unpaid rate waits).
  zeitraum_je_rate boolean,
  -- Documents that supplement the contract (a Nachtrag, a statement of the Steuernummer).
  weitere_belege uuid[] not null default '{}',
  -- The statements of the contract besides the amounts (fields of an Eingangsrechnung).
  angaben jsonb not null default '{}',
  erstellt_am timestamptz not null
);
select decuma_mandant_table('fixkosten');

-- The amount from a date on, as the contract or a Nachtrag states it; a change is a new row, the
-- newest row with `ab` up to a date counts for it.
create table fixkosten_betrag (
  mandant_id uuid not null references mandant,
  id uuid primary key,
  fixkosten_id uuid not null references fixkosten,
  ab date not null,
  brutto numeric(15, 2) not null check (brutto > 0),
  netto numeric(15, 2),
  steuer numeric(15, 2),
  steuersatz numeric(5, 2),
  -- The document that states it (the contract, or a Nachtrag) and its date.
  beleg_id uuid not null references beleg,
  datum date not null,
  am timestamptz not null,
  check ((netto is null) = (steuer is null)),
  check (netto is null or netto + steuer = brutto)
);
create index on fixkosten_betrag (fixkosten_id, ab);
select decuma_mandant_table('fixkosten_betrag');
select decuma_insert_only('fixkosten_betrag');

-- The expected expense of one date of a series, and the Buchung that completed it.
create table fixkosten_lauf (
  mandant_id uuid not null references mandant,
  id uuid primary key,
  fixkosten_id uuid not null references fixkosten,
  termin date not null,
  buchung_id uuid references buchung,
  erfuellt_am timestamptz,
  am timestamptz not null,
  unique (fixkosten_id, termin)
);
select decuma_mandant_table('fixkosten_lauf');
