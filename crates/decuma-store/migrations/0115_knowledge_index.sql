-- The index of Wissen for the search (#238): sections of a published knowledge base, the same for
-- every Mandant, rebuilt by the server at its start from DECUMA_KNOWLEDGE_DIR (empty without it).
create table knowledge_section (
  path text not null,
  anchor text not null,
  heading text not null,
  body text not null,
  tsv tsvector generated always as (
    setweight(to_tsvector('german', heading), 'A') || setweight(to_tsvector('german', body), 'C')
  ) stored,
  primary key (path, anchor)
);
create index on knowledge_section using gin (tsv);

-- One row per document: its title and the vector of all its text (a query's words must all occur
-- in one document; the best section is the hit).
create table knowledge_document (
  path text primary key,
  title text not null,
  -- the document's published address (DECUMA_KNOWLEDGE_URL and its path); a hit adds the anchor
  url text not null,
  tsv tsvector not null
);
create index on knowledge_document using gin (tsv);

grant select, insert, update, delete on knowledge_section, knowledge_document to decuma_app;
