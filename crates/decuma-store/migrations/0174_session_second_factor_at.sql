-- When a session last showed a code of the second factor (the sign-in with the code, switching the
-- factor on, session.confirm_second_factor): a marked Command of a person's session needs one
-- within the step-up validity (ADR 0036). Null: never in this session.
alter table sitzung add column second_factor_at timestamptz;
