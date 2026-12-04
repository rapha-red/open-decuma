-- English names for internal objects (naming policy, ADR 0048): the table of secrets at rest and the
-- trigger that keeps an issued invoice unchanged. Renames only: rows, policies, grants, row-level
-- security (enabled and forced) and the trigger's behaviour stay as they are.
alter table geheimnis rename to secret;
alter table secret rename column art to kind;
alter table secret rename column wert to value;
alter table secret rename constraint geheimnis_art_check to secret_kind_check;
alter table secret rename constraint geheimnis_mandant_id_fkey to secret_mandant_id_fkey;
alter index geheimnis_pkey rename to secret_pkey;

alter function decuma_rechnung_unveraenderlich() rename to decuma_invoice_immutable;
alter trigger rechnung_unveraenderlich on rechnung rename to invoice_immutable;
