-- The spouse under Zusammenveranlagung as a statement of the running tax estimate (#32; kb
-- einkommensteuer/steuerschaetzung-und-ruecklage.md, "Andere Einkünfte der Person").
alter table estimate_input drop constraint estimate_input_art_check;
alter table estimate_input add constraint estimate_input_art_check
  check (art in ('forecast', 'questionnaire', 'business', 'wages', 'other_income', 'capital_income', 'vorsorge', 'church', 'prepayments', 'spouse'));
