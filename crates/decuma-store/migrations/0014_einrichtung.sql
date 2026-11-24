-- Einrichtungscodes (ADR 0036): one-time codes the operator makes on the server with
-- `decuma einrichtungslink`, so that registration can stay closed while the instance has no
-- Account. Only the SHA-256 of a code is stored. Global: no Account exists yet when one is made.
create table einrichtungscode (
  id uuid primary key,
  code_hash bytea not null unique,
  erstellt_am timestamptz not null,
  gueltig_bis timestamptz not null,
  eingeloest_am timestamptz
);
grant select, insert, update on einrichtungscode to decuma_app;

-- Wrong codes, for the lock after five within five minutes; time only.
create table einrichtungscode_fehler (
  at timestamptz not null
);
create index on einrichtungscode_fehler (at);
grant select, insert on einrichtungscode_fehler to decuma_app;
