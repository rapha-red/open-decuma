-- Year-end checks (ADR 0042): the year lock keeps the checks that were open when the person
-- closed the year anyway, with the confirmation and its reason; the answers of the closing keep
-- the order they came in (two at the same instant no longer read at random).

alter table jahressperre add column offene_pruefungen jsonb not null default '[]';
alter table jahressperre add column bestaetigt boolean not null default false;
alter table jahressperre add column grund text;
alter table jahressperre add check (not bestaetigt or coalesce(grund, '') <> '');

alter table abschluss_angabe add column nr int;
alter table abschluss_angabe disable trigger insert_only;
update abschluss_angabe a set nr = x.nr
  from (select id, row_number() over (partition by mandant_id, betrieb_id, jahr, schluessel order by erfasst_am, id) as nr
          from abschluss_angabe) x
 where x.id = a.id;
alter table abschluss_angabe enable trigger insert_only;
alter table abschluss_angabe alter column nr set not null;
alter table abschluss_angabe add unique (mandant_id, betrieb_id, jahr, schluessel, nr);
