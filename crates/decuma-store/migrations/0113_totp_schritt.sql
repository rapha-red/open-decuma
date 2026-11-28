-- The time step of the last TOTP code that signed in (RFC 6238 section 5.2): a code is accepted
-- once; a later sign-in needs a code of a later step.
alter table account add column totp_schritt bigint;
