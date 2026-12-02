-- Failed sign-ins back off per address and source, whether the address has an Account or not:
-- each failure keeps the SHA-256 of the normalised address beside its source. Rows older than
-- the window are deleted by the next failure (the source is personal data, kept no longer than
-- the throttle needs it).
alter table anmeldefehler_adresse add column email_hash bytea;
create index on anmeldefehler_adresse (at);
grant delete on anmeldefehler_adresse to decuma_app;
-- A completed password reset lifts the throttle of the Account (the failure rows stay, the table
-- is insert-only) and makes the source it was completed from count as the owner's.
alter table account add column sign_in_failures_cleared_at timestamptz;
alter table account add column sign_in_cleared_source text;
-- A confirmation link of an Account registered through an invitation carries the invitation; the
-- invitation is accepted when the address is confirmed.
alter table email_link add column invitation jsonb;
-- Wrong codes of the second factor are counted per Account across sources.
alter table anmeldefehler add column code boolean not null default false;
