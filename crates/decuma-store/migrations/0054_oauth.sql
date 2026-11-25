-- Remote MCP with OAuth (ADR 0046): a connected app is an API-Schlüssel of the person who
-- connected it, for one Mandant; its codes and tokens are short-lived hashes next to it.

-- Programs that registered themselves (RFC 7591); a program with a Client ID Metadata Document
-- needs no row. Name and redirect addresses only. `verbunden_am`: the first consent; a program
-- without one is removed a day after registering (the instance clock).
create table oauth_client (
  client_id uuid primary key,
  client_name text not null,
  redirect_uris text[] not null,
  erstellt_am timestamptz not null,
  verbunden_am timestamptz
);
grant select, insert, delete on oauth_client to decuma_app;
grant update (verbunden_am) on oauth_client to decuma_app;

-- The connected app of a key (its client_id); null for a key a person created by hand.
alter table api_schluessel add column oauth_client_id text;

-- Authorization codes, access and refresh tokens of a connected app: the hash of the secret only.
create table oauth_token (
  mandant_id uuid not null references mandant,
  id uuid primary key,
  schluessel_id uuid not null references api_schluessel,
  art text not null check (art in ('code', 'access', 'refresh')),
  token_hash bytea not null,
  client_id text not null,
  laeuft_ab_am timestamptz not null,
  verbraucht_am timestamptz,
  -- only for a code: what the token request must repeat
  redirect_uri text,
  code_challenge text,
  resource text
);
select decuma_mandant_table('oauth_token');
