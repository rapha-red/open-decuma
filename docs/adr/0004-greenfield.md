# ADR 0004: Greenfield; other projects are references

Status: accepted (2026-11-22).

Existing open-source bookkeeping projects cover parts of the scope. Decuma is nevertheless written from scratch, and other projects are read as references for how a problem was solved, not used as a base. Reason: the command layer, the isolation model and the release flow shape every table, and retrofitting them onto another project's model costs more than building on them from the first line.
