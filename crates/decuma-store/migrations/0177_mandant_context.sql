-- The Mandant's context in the owner's words (master_data.set context): what the company does, or
-- for a household the person's profession and situation. Read by agents before they judge a Beleg;
-- not tax-relevant, not date-versioned. Null when not given.
alter table mandant add column context text check (char_length(context) <= 1000);
