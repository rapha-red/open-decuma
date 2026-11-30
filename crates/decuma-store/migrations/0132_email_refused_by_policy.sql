-- A message the installation's policy refused before it was received (a limit of the plan, say): the
-- sender hears a neutral refusal, the Mandant sees the message as refused with the policy's reason.
alter table email_nachricht drop constraint email_nachricht_grund_check;
alter table email_nachricht add constraint email_nachricht_grund_check
  check (grund in ('absender_nicht_erlaubt', 'ohne_anhang', 'zu_gross', 'refused_by_policy'));
alter table email_nachricht add column refusal jsonb;
