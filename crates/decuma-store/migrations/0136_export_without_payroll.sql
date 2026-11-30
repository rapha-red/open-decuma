-- A download reference of an export without payroll (for a person without "Sieht Lohn").
alter table datei_ref drop constraint datei_ref_inhalt_check;
alter table datei_ref add constraint datei_ref_inhalt_check
  check (inhalt in ('export', 'belege', 'export_without_payroll', 'belege_without_payroll'));
