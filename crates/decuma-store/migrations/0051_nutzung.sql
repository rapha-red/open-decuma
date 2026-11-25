-- What the person uses Decuma for (D-290): decides only how the app addresses them
-- ("dein Unternehmen", "dein Haushalt", "Mandant" for several). Null: not answered.
alter table account
  add column nutzung text check (nutzung in ('unternehmen', 'haushalt', 'mehrere'));
