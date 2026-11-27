-- ustva9: payment providers (Zahlungsdienstleister) as master data, with one method per provider for the day
-- a payment through it counts as received under Istversteuerung (kb umsatzsteuer/soll-und-istversteuerung.md,
-- "Vereinnahmung über Zahlungsdienstleister und Marktplätze": asked once per provider, stored with its date,
-- applied uniformly), and the marker of a bank credit as the payout of a provider.
create table zahlungsdienstleister (
  mandant_id uuid not null references mandant,
  id uuid primary key,
  name text not null check (name <> ''),
  sitz text not null check (sitz in ('inland', 'eu', 'drittland')),
  vereinnahmung text check (vereinnahmung in ('customer_payment', 'available_balance', 'bank_credit')),
  vereinnahmung_seit date,
  angelegt_am timestamptz not null,
  check ((vereinnahmung is null) = (vereinnahmung_seit is null))
);
select decuma_mandant_table('zahlungsdienstleister');
-- A Bankumsatz never changes (insert-only): the marker is a fact of its own, once per line.
create table auszahlung (
  mandant_id uuid not null references mandant,
  id uuid primary key,
  umsatz_id uuid not null unique references bankumsatz,
  zahlungsdienstleister_id uuid not null references zahlungsdienstleister,
  erfasst_am timestamptz not null
);
select decuma_mandant_table('auszahlung');
select decuma_insert_only('auszahlung');
