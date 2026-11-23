# ADR 0015: Filing without the official library is first-class; capabilities that depend on a grant sit behind feature flags

Status: accepted (2026-11-23). Extends ADR 0009.

Access to the official transmission library depends on a registration that may come late. So the ways that need no grant are built to full quality and do not wait: the input sheet for typing into the official portal, an upload file where the portal accepts one (Umsatzsteuer-Voranmeldung, Zusammenfassende Meldung), and assisted filling of the portal on the user's own machine with the user's own certificate, for example by the user's agent. In all of them the certificate stays on the user's machine; the product never logs in to the portal from a server. Only the E-Bilanz has no such way.

A capability that depends on an outside grant is shown only when its feature flag is on: the flag is configuration of the installation, and with it off the capability is absent from the command surface, every screen and every text. The product never shows something that does not exist.

Considered: waiting for the library before offering any filing (blocks everything on a third party), and hiding unavailable ways only in the release screen (leaves promises in other texts).
