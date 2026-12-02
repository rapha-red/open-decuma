-- One entry per purchase line (§ 6 Abs. 2 Satz 1 EStG: the GWG limits hold per Wirtschaftsgut): two
-- assets bought on one Konto in one Buchung are two entries. An earlier entry names no line and
-- keeps holding its Konto of the Buchung.
alter table anlage add column pos int;
alter table anlage drop constraint anlage_mandant_id_buchung_id_konto_key;
alter table anlage add unique nulls not distinct (mandant_id, buchung_id, konto, pos);
