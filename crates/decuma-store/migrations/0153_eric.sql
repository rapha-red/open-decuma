-- Transmission through ERiC with the Mandant's own certificate (ADR 0055).
alter table geheimnis drop constraint geheimnis_art_check;
alter table geheimnis add constraint geheimnis_art_check check (art in ('webhook', 'elster_certificate', 'elster_pin'));

-- What may be shown of the certificate; the PKCS#12 and the PIN are in geheimnis (ref_id = id).
create table elster_certificate (
  mandant_id uuid primary key references mandant,
  id uuid not null unique,
  fingerprint bytea not null check (length(fingerprint) = 32),
  notice_url text not null,
  -- The end of its validity, read by the official library when it was stored.
  valid_until timestamptz not null,
  actor jsonb not null,
  stored_at timestamptz not null
);
select decuma_mandant_table('elster_certificate');

-- The intent to send, committed before the worker starts.
create table eric_attempt (
  mandant_id uuid not null references mandant,
  id uuid primary key,
  meldung text not null,
  meldungsart text not null,
  -- The period, so that a Meldung of another period (a changed Voranmeldungszeitraum) sees it too.
  von date not null,
  bis date not null check (bis >= von),
  version int not null check (version >= 1),
  freigabe_id uuid not null references meldung_freigabe,
  hash bytea not null check (length(hash) = 32),
  mode text not null check (mode in ('test', 'live')),
  -- The number of the attempt of this Meldung: two Commands that saw the same attempts cannot both begin one.
  attempt_no int not null check (attempt_no >= 1),
  -- The data set as handed to the worker, with the placeholder in place of the sender's number.
  dataset_sha256 bytea not null check (length(dataset_sha256) = 32),
  certificate_id uuid not null,
  actor jsonb not null,
  started_at timestamptz not null,
  unique (mandant_id, meldung, attempt_no)
);
select decuma_mandant_table('eric_attempt');
select decuma_insert_only('eric_attempt');

-- What the worker answered. No row, or 'unknown': it may have left.
create table eric_attempt_result (
  mandant_id uuid not null references mandant,
  attempt_id uuid primary key references eric_attempt,
  outcome text not null check (outcome in ('accepted', 'rejected', 'unknown')),
  transferticket text check (transferticket <> ''),
  reason text,
  protocol jsonb not null,
  protocol_file bytea,
  at timestamptz not null,
  check (outcome <> 'accepted' or transferticket is not null)
);
select decuma_mandant_table('eric_attempt_result');
select decuma_insert_only('eric_attempt_result');

-- What a person found out about an unknown one.
create table eric_attempt_resolution (
  mandant_id uuid not null references mandant,
  attempt_id uuid primary key references eric_attempt,
  outcome text not null check (outcome in ('arrived', 'not_arrived')),
  transferticket text check (transferticket <> ''),
  actor jsonb not null,
  at timestamptz not null,
  check ((outcome = 'arrived') = (transferticket is not null))
);
select decuma_mandant_table('eric_attempt_resolution');
select decuma_insert_only('eric_attempt_resolution');

-- A transmission only the journal knows (this database was restored from before it): what a person
-- found out about it, one by one.
create table eric_journal_resolution (
  mandant_id uuid not null references mandant,
  attempt_id uuid primary key,
  meldung text not null,
  meldungsart text not null,
  von date not null,
  bis date not null check (bis >= von),
  version int not null check (version >= 1),
  started_at timestamptz not null,
  outcome text not null check (outcome in ('arrived', 'not_arrived')),
  transferticket text check (transferticket <> ''),
  actor jsonb not null,
  at timestamptz not null,
  check ((outcome = 'arrived') = (transferticket is not null))
);
select decuma_mandant_table('eric_journal_resolution');
select decuma_insert_only('eric_journal_resolution');

-- The journal this Mandant's live transmissions are written to, since the first one; the journal has
-- the same id. An empty or another directory is seen by it.
create table eric_journal (
  mandant_id uuid primary key references mandant,
  id uuid not null
);
select decuma_mandant_table('eric_journal');
select decuma_insert_only('eric_journal');
