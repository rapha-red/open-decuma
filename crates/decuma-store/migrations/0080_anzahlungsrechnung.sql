-- Anzahlungsrechnung and Schlussrechnung (#124; kb buchfuehrung/skonto-anzahlung-forderungsausfall.md,
-- § 13 Abs. 1 Nr. 1 Buchst. a Satz 4, § 14 Abs. 5 UStG, Abschnitt 14.8 UStAE).
-- An Anzahlungsrechnung posts no Buchung: its Offener Posten is the Rechnung itself, and a payment of
-- it names the Rechnung in zahlung.posten_id (so that column no longer always names a Buchung).
-- A Schlussrechnung names the Anzahlungsrechnungen it settles; the Verrechnung of what was received
-- on them is a zahlung of its Posten with weg 'verrechnung'.
alter table rechnung drop constraint rechnung_art_check;
alter table rechnung add constraint rechnung_art_check
  check (art in ('rechnung', 'storno', 'korrektur', 'berichtigung', 'anzahlung', 'schluss'));
alter table rechnung add column anzahlungen uuid[] not null default '{}';
alter table rechnung add column leistung_nicht_vereinbart boolean not null default false;
alter table rechnung add column beleg_id uuid references beleg;

alter table zahlung drop constraint zahlung_posten_id_fkey;
alter table zahlung drop constraint zahlung_art_check;
alter table zahlung add constraint zahlung_art_check check (art in ('forderung', 'verbindlichkeit', 'anzahlung'));
alter table zahlung drop constraint zahlung_weg_check;
alter table zahlung add constraint zahlung_weg_check
  check (weg in ('bank', 'bar', 'privat_ausgelegt', 'erlass', 'verrechnung'));
