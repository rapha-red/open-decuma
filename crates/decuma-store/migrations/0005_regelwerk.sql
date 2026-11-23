-- Regelwerk: versioned rule data (Kontenrahmen, Steuerschlüssel, Formulardefinitionen, Fristen),
-- loaded from the files embedded in the binary at start-up (decuma-regelwerk). Global: the same
-- for every Mandant. A loaded version never changes; a correction is a new version.

create table regelwerk_version (
  art text not null check (art in ('kontenrahmen', 'steuerschluessel', 'formulardefinition', 'frist')),
  kennung text not null,
  gueltig_ab date not null,
  gueltig_bis date check (gueltig_bis >= gueltig_ab),
  quelle_url text not null,
  abgerufen_am date not null,
  verifikation jsonb not null,
  inhalt jsonb not null,
  inhalt_hash bytea not null,
  geladen_am timestamptz not null,
  primary key (art, kennung, gueltig_ab)
);
select decuma_insert_only('regelwerk_version');
grant select, insert on regelwerk_version to decuma_app;
