-- The Mandant's standing declaration "Rechnungen liegen mir in der Regel am Rechnungsdatum vor"
-- (kb buchfuehrung/belegfunktion-und-aufbewahrung.md, "Tag des Rechnungsbesitzes beim
-- Nacherfassen", Nummer 7): on by default; the one-time notice on the Eingang once seen. A day of
-- receipt the setting gave is marked as such (`by_setting`); a later answer adds a row.
alter table eingang_einstellung
  add column invoice_held_from_invoice_date boolean not null default true,
  add column invoice_held_notice_seen_at timestamptz;
alter table rechnungsbesitz add column by_setting boolean not null default false;

-- The protocol of the setting (GoBD Rz. 89, 111; kb Nummer 7): the default at the creation of a
-- Mandant, the default set when the setting came for a Mandant that existed before (author: the
-- system), and every change by a person, each with its time. Insert-only.
create table invoice_held_setting_log (
  mandant_id uuid not null references mandant,
  nr bigint generated always as identity,
  at timestamptz not null,
  actor jsonb not null,
  value boolean not null,
  source text not null check (source in ('default_at_creation', 'default_at_introduction', 'changed')),
  primary key (mandant_id, nr)
);
select decuma_mandant_table('invoice_held_setting_log');
select decuma_insert_only('invoice_held_setting_log');

-- Every Mandant that exists now gets the setting on (owner decision of 04.12.2026, default on): one
-- entry each, by the system. The one-time notice on the Eingang tells the person.
do $$
declare
  m uuid;
begin
  for m in select id from mandant_verzeichnis loop
    perform set_config('decuma.mandant_id', m::text, true);
    insert into invoice_held_setting_log (mandant_id, at, actor, value, source)
      values (m, now(), '{"kind": "system", "name": "migration 0173"}',
        coalesce((select invoice_held_from_invoice_date from eingang_einstellung), true), 'default_at_introduction');
  end loop;
  perform set_config('decuma.mandant_id', '', true);
end $$;
