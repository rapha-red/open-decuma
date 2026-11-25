-- #132: the day the Finanzamt announced its notice that a Betrieb has to keep books (§ 141 Abs. 2
-- Satz 1 AO); from the following Wirtschaftsjahr its Einnahmenüberschussrechnung is refused.
alter table betrieb add column buchfuehrungspflicht_mitteilung_am date;
