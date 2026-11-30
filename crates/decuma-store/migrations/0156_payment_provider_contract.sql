-- The contract with a payment provider decides the day a payment through it is received under
-- Istversteuerung (kb umsatzsteuer/soll-und-istversteuerung.md, "Vereinnahmung über
-- Zahlungsdienstleister und Marktplätze", Regeln 1 to 8): a person's answer, every answer kept.
create table zahlungsdienstleister_vertrag (
  mandant_id uuid not null references mandant,
  id uuid primary key,
  zahlungsdienstleister_id uuid not null references zahlungsdienstleister,
  nr int not null check (nr > 0),
  contract text not null check (contract in ('collects', 'buys_claim', 'platform_is_customer')),
  answered_at timestamptz not null,
  actor jsonb not null,
  unique (zahlungsdienstleister_id, nr)
);
select decuma_mandant_table('zahlungsdienstleister_vertrag');
select decuma_insert_only('zahlungsdienstleister_vertrag');

-- The customer's payment at the provider, before the payout: on the Geldtransit Konto.
alter table zahlung drop constraint zahlung_weg_check;
alter table zahlung add constraint zahlung_weg_check
  check (weg in ('bank', 'bar', 'privat_ausgelegt', 'erlass', 'verrechnung', 'payment_provider'));

-- A recorded answer "available_balance" or "bank_credit" stays as it was and is asked again, and an
-- open question with the three days is withdrawn for the question about the contract. The
-- answer "customer_payment" is the day of a provider that collects and stays. Per Mandant: the
-- migration owner reads under forced row-level security.
do $$
declare
  m uuid;
  p record;
  v uuid;
begin
  for m in select id from mandant_verzeichnis loop
    perform set_config('decuma.mandant_id', m::text, true);
    for p in
      select z.id, z.name, z.vereinnahmung, (select min(b.id::text)::uuid from betrieb b where b.haupt) as betrieb,
        (select r.vorgang_id from rueckfrage r where r.art = 'payout_receipt_method' and r.zustand = 'offen'
           and r.bezug->>'payment_provider_id' = z.id::text order by r.erstellt_am limit 1) as vorgang
      from zahlungsdienstleister z
      where z.vereinnahmung is distinct from 'customer_payment'
        and exists (select 1 from stammdaten_stand s where s.feld = 'besteuerungsart' and s.wert = '"ist"'::jsonb)
        and (z.vereinnahmung is not null or exists (select 1 from rueckfrage r where r.art = 'payout_receipt_method'
           and r.zustand = 'offen' and r.bezug->>'payment_provider_id' = z.id::text))
    loop
      continue when p.betrieb is null and p.vorgang is null;
      update rueckfrage set zustand = 'zurueckgezogen' where art = 'payout_receipt_method' and zustand = 'offen'
        and bezug->>'payment_provider_id' = p.id::text;
      update vorgang w set zustand = 'erledigt_ohne_buchung', erledigt_grund = 'rueckfrage_beantwortet', geaendert_am = now()
        from rueckfrage r where r.vorgang_id = w.id and r.art = 'payout_receipt_method' and r.zustand = 'zurueckgezogen'
        and r.bezug->>'payment_provider_id' = p.id::text and w.zustand = 'rueckfrage' and w.id is distinct from p.vorgang
        and not exists (select 1 from rueckfrage o where o.vorgang_id = w.id and o.zustand = 'offen');
      v := p.vorgang;
      if v is null then
        v := gen_random_uuid();
        insert into vorgang (mandant_id, id, betrieb_id, zustand, erstellt_am, erstellt_von, geaendert_am)
          values (m, v, p.betrieb, 'rueckfrage', now(), '{"kind": "system", "name": "migration"}', now());
      end if;
      insert into rueckfrage (mandant_id, id, vorgang_id, art, antworten, zustand, erstellt_am, bezug)
        values (m, gen_random_uuid(), v, 'payment_provider_contract',
          '["collects", "buys_claim", "platform_is_customer"]', 'offen', now(),
          jsonb_build_object(
            'payment_provider_id', p.id, 'proposed', 'collects',
            'zeile', format('Vertrag mit %s', p.name),
            'frage_de', format('Zieht %1$s die Zahlungen deiner Kunden für dich ein, kauft %1$s deine Forderungen, oder ist %1$s selbst dein Kunde? Das steht in deinem Vertrag.', p.name),
            'frage_en', format('Does %1$s collect your customers'' payments for you, buy your claims, or is it your customer itself? Your contract says which.', p.name),
            'antwort_texte_de', '{"collects": "Zieht für mich ein", "buys_claim": "Kauft meine Forderungen", "platform_is_customer": "Ist selbst mein Kunde"}'::jsonb,
            'antwort_texte_en', '{"collects": "Collects for me", "buys_claim": "Buys my claims", "platform_is_customer": "Is my customer itself"}'::jsonb));
    end loop;
  end loop;
  perform set_config('decuma.mandant_id', '', true);
end $$;
