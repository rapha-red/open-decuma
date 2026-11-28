-- The reason of a returned payment as the bank delivers it (camt TxDtls/RtrInf; fix33, vw-zahl-017):
-- a credit with it reopens the direct debit it brings back, and the Frist shows it.
alter table bankumsatz add column return_reason text;
