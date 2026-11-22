# ADR 0007: One database, shared schema, row-level security per Mandant

Status: accepted (2026-11-22).

All Mandanten share one database and one schema. Every row carries the Mandant id, row-level security compares it with a setting that is set per transaction, and the application role can neither bypass the policies nor update or delete immutable tables. A filing is computed from the journals of one Mandant only; Umsatzsteuer-Organschaft across companies is therefore not supported at first and is named as an unsupported case. A natural person's Mandant may hold two persons so that a joint Einkommensteuererklärung stays inside one Mandant.

Considered: a database or schema per Mandant (stronger separation, but cost and migrations grow with every customer). The isolation is a security boundary and gets an independent review before launch.
