# ADR 0008: Ports are Rust traits with HTTP providers; no plugin system

Status: accepted (2026-11-22). For the model ports (OCR, decision, Hinweise) the generic HTTP provider is superseded by ADR 0049: they ship as traits with fakes, the provider is the operator's.

OCR, decision models, bank access, the agent runtime and transmission to the tax authority are ports: Rust traits in the open layer, each with a generic HTTP provider so that a self-hoster can attach any endpoint. A hosted product is built by compiling the open crates together with closed crates that implement the ports. There is no plugin loading at run time.

Reason: a plugin system is an interface that has to stay stable for strangers, and it is a second way to run code inside the process that holds the books. Compile-time composition gives extension without either cost. No core workflow requires a model: every port has a manual fallback.
