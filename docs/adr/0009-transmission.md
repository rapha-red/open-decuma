# ADR 0009: Transmission port; release bound to a hash; ERiC in its own process

Status: accepted (2026-11-22).

Filings reach the tax authority through one port with several ways: by hand in the authority's portal with an input sheet (no external dependency, built first), through the official library ERiC with the user's own certificate, and later hardware tokens. A hosted operator can add transmission on the user's behalf. On every way the same rule holds: a human releases one exact state of the filing, identified by its hash; any change voids the release; there is no standing release; and the protocol is stored with the filing. A technically rejected transmission leaves the release valid as long as no value changed.

ERiC is loaded by a separate small process and is never in this repository or in a public image: its licence does not allow redistribution, native code must not be able to take the server down, and the process can run only while needed. Operators fetch it from the official source.
