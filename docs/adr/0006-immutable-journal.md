# ADR 0006: Immutable double-entry journal; filings are computed from it

Status: accepted (2026-11-22).

One double-entry journal per Betrieb. A Buchung never changes after posting; a correction is a Storno plus a new Buchung through one command. Proposals and drafts live outside the journal. Every Buchung cites a Beleg or an Eigenbeleg. Every figure of a filing is computed from Buchungen by a versioned form definition and can be traced back to the documents; nobody types a Kennzahl. EÜR is a report over the same journal, not a second bookkeeping mode. After a filing was transmitted its period is locked and later changes lead to a corrected filing.

Reason: the GoBD requirement of unalterable records is met from the moment of posting instead of by a later lock, and the release of a filing can be bound to a hash of values that are fully determined by the journal.

Considered: a simple income and expense list for small businesses (cheaper to build, but a second model and no path to Bilanz), and editable bookings with a change history.
