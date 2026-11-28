-- Payroll visibility (Lohn 1, ADR 0040): the Account a Regel and a webhook act for (who created
-- it, and who changed it last; the lesser rights of both apply), and the index the hidden payroll
-- rows follow a Korrektur by.
create index buchung_korrektur_von on buchung (korrektur_von);
alter table regel add column erstellt_von uuid, add column geaendert_von uuid;
alter table webhook add column erstellt_von uuid, add column geaendert_von uuid;

-- From the Command-Log: a person's Account, or the creator of the API-Schlüssel that acted. The
-- owner reads every Mandant's rows here only without forced row-level security.
alter table command_log no force row level security;
alter table api_schluessel no force row level security;
alter table regel no force row level security;
alter table webhook no force row level security;
create function pg_temp.konto_von(a jsonb) returns uuid language sql as $$
  select case a->>'kind'
    when 'human' then (a->>'account_id')::uuid
    when 'api_schluessel' then (select k.erstellt_von from api_schluessel k where k.id = (a->>'id')::uuid)
  end
$$;
update regel r set
  erstellt_von = (select pg_temp.konto_von(c.actor) from command_log c
    where c.mandant_id = r.mandant_id and c.command = 'rule.create' and c.result->>'rule_id' = r.id::text
    order by c.seq limit 1),
  geaendert_von = (select pg_temp.konto_von(c.actor) from command_log c
    where c.mandant_id = r.mandant_id and c.command = 'rule.update' and c.payload->>'rule_id' = r.id::text
    order by c.seq desc limit 1);
update webhook w set
  erstellt_von = (select pg_temp.konto_von(c.actor) from command_log c
    where c.mandant_id = w.mandant_id and c.command = 'webhook.create' and c.result->>'webhook_id' = w.id::text
    order by c.seq limit 1),
  geaendert_von = (select pg_temp.konto_von(c.actor) from command_log c
    where c.mandant_id = w.mandant_id and c.command = 'webhook.update' and c.payload->>'webhook_id' = w.id::text
    order by c.seq desc limit 1);
alter table command_log force row level security;
alter table api_schluessel force row level security;
alter table regel force row level security;
alter table webhook force row level security;
