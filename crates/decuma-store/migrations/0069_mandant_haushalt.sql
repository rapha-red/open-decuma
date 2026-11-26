-- The kind of a natürliche Person: a household (Einkommensteuererklärung, Belege) keeps the private
-- shell when it adds a Betrieb; a Selbstständige gets the shell of a business. Null: not stated
-- (Mandanten from before), read as a household while it has no Betrieb.
alter table mandant add column haushalt boolean;
alter table mandant add constraint mandant_haushalt_art check (haushalt is null or mandantenart = 'natuerliche_person');
