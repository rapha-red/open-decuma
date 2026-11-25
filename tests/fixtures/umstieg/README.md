# Second synthetic set of books: switching from another program (Migration 1, #126)

Written fresh, invented: a Muster GmbH (SKR04, monthly Voranmeldung, Soll) that kept its books
elsewhere for the first quarter of 2026 and switches on 1 April 2026.

- `EXTF_Buchungsstapel_2026Q1.csv`: DATEV-Format Buchungsstapel (Windows-1252), January to March:
  opening entries against 9000, an outgoing invoice on the automatic account 4400 and an incoming
  one with BU-Schlüssel 9 on two Sachkonten (gross amounts; the net account is asked), payments, rent, one Konto outside the Kontenrahmen (6390).
- `susa-2026-03-31.csv`: the old program's Summen- und Saldenliste at the cut (Soll minus Haben),
  with one built-in difference: it shows the 300,00 on 6300 where the file has 6390.
- The test records March as filed elsewhere with Kennzahl 66 at 90,00 (the import gives 95,00).
