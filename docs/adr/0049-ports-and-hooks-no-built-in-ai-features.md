# ADR 0049: Ports and hooks, no built-in AI features

Status: accepted (2026-11-26). Supersedes the generic chat-completions provider of ADR 0045 and, for the model ports, the "generic HTTP provider" of ADR 0008.

## Context

ADR 0045 added a ready-made provider for any OpenAI-compatible endpoint, with its own instructions to the model, configured by `DECUMA_LESUNG=http` and `DECUMA_ENTSCHEIDUNG=http`. A built-in provider is a feature: its instructions, request shape and defaults are a product choice that every installation inherits, has to be maintained against moving model APIs, and invites the expectation that the open build reads Belege or answers questions well. The application layer does not need it: every core workflow works without a model (ADR 0008).

## Decision

The project provides the toolbox; implementations are up to the operator.

- **Shipped:** the ports as traits with typed request and result schemas (`Lesen`, `Entscheiden`, `HinweisQuelle`, with `Seite`, `Lesergebnis`, `Frage`, `Antwort`, `HinweisVorschlag`, `Verbrauch`); usage reporting through the Events `lesung.verbrauch` and `entscheidung.verbrauch`; the outbox, Events and webhooks; the hook that asks a registered decision port after the Regeln (ADR 0045), which does not exist when none is registered; the tool catalogue, dry run and Freigaberichtlinie (ADR 0044); the deterministic fakes for tests and `decuma dev` (`DECUMA_LESUNG=fake`, `DECUMA_ENTSCHEIDUNG=fake`, `DECUMA_HINWEISQUELLE=fake`); the SDKs; and `https://decuma.de/en/docs/developers/ports-hooks`, which shows both ways to plug in a provider: implement the trait in a binary built with the open crates, or run an external service against the SDK.
- **Not shipped:** any model provider, instructions to a model, harness, agent or chat. The `http` values of `DECUMA_LESUNG` and `DECUMA_ENTSCHEIDUNG` and their variables are removed; any value other than empty, or `fake` under `decuma dev`, stops the start.
- **The app promises nothing it does not have.** The open edition shows no line about reading or questions and no advertisement for another offer; text about a reading appears only where a reading exists (a provider registered, a Beleg read).

## Consequences

- An operator who used `DECUMA_LESUNG=http` gets a refusal at start and moves to their own implementation (`https://decuma.de/en/docs/developers/ports-hooks`).
- The port contracts stay the stable surface for every implementation; changing them is a breaking change of this repository.
- A provider is free to choose model, endpoint, instructions and threshold; none of that is recorded here.
