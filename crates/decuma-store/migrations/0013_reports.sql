-- Reports 1 (#129, ADR 0032): rule sets of the Gliederung and the BWA.
alter table regelwerk_version drop constraint regelwerk_version_art_check;
alter table regelwerk_version add constraint regelwerk_version_art_check
  check (art in ('kontenrahmen', 'steuerschluessel', 'kategorie', 'formulardefinition', 'frist', 'grenze',
                 'gliederung', 'bwa'));
