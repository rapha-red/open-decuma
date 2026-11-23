# ADR 0014: E-mail: a receiver inside the binary, sending through plain SMTP

Status: accepted (2026-11-23).

Documents reach a Mandant by e-mail, and invoices and reminders leave by e-mail. Neither needs a mailbox of its own. Receiving: the binary contains a small SMTP receiver for a subdomain; it accepts mail only for existing Mandant addresses (a name plus a random suffix, so that addresses cannot be guessed), enforces a size limit and an optional sender allow-list, stores the message and turns each attachment into a Beleg; everything else is refused at SMTP level. Sending sits behind one small port whose open provider is plain SMTP, so that a self-hosted installation works with any mail account; a hosted operator can add a transactional service behind the same port. Outgoing mail carries the Mandant's name and a Reply-To to the Mandant's own address, and delivery events are recorded with the document.

Considered: an inbound e-mail service (less code, but a further processor that sees documents, and a dependency a self-hoster would have to buy), and a mailbox per Mandant fetched by IMAP (set-up work for every user).

Consequence: the operator's host must accept inbound connections on port 25.
