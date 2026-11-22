# ADR 0010: One rule mechanism for Kontierung, automation and approval policy

Status: accepted (2026-11-22).

Booking rules, automations ("when this happens, do that") and the approval policy are the same thing: a condition over events and a command. So there is one declarative, deterministic rule mechanism, stored as data. The approval policy is data as well and has a shipped default; the only rule fixed in code is that the release of a transmission can be given by a human of the Mandant alone.

Reason: three separate engines would each need an editor, a log and tests. A hosted product can add model-based steps to the same mechanism without changing it.
