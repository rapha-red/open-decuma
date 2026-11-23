-- Reference seed: the synthetic Muster GmbH. Until Commands exist (Foundation 4) it is
-- written by SQL as the application role; afterwards it becomes a script of Commands.
select set_config('decuma.mandant_id', '00000000-0000-4000-8000-000000000001', true);
insert into mandant (mandant_id, anzeigename, erstellt_am)
values ('00000000-0000-4000-8000-000000000001', 'Muster GmbH', '2026-01-01T09:00:00Z');
