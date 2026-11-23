-- Belegablage: one metadata row per stored file and Mandant. The file itself lies unchanged in
-- the object storage under <mandant_id>/<hex of hash> (decuma-belege). Kanal and Einlieferung
-- are added by the Eingang ticket.

create table beleg (
  mandant_id uuid not null references mandant,
  hash bytea not null check (length(hash) = 32),
  groesse bigint not null check (groesse >= 0),
  medientyp text not null,
  eingang_am timestamptz not null,
  primary key (mandant_id, hash)
);
select decuma_mandant_table('beleg');
select decuma_insert_only('beleg');
