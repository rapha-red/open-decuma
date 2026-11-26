# ADR 0013: Tax rules are versioned data with a primary source; quality is enforced in the pipeline

Status: accepted (2026-11-22).

Kontenrahmen, Steuerschlüssel, form definitions and deadlines are versioned data, not code. Every entry carries its primary source with URL and retrieval date and a verification status; the build fails without a source. Correctness is enforced in-house: a second independent derivation, golden tests, official validators in the local gate, and the official plausibility check before every transmission. The verification status of the rules used is visible on the release screen. There is no gate that requires a tax adviser.

The duties of a software maker under § 87c AO (test before each productive release, protocols kept five years, a Programmbeschreibung that states scope and unsupported cases) are requirements of the release pipeline. [Source: § 87c AO, https://www.gesetze-im-internet.de/ao_1977/__87c.html, retrieved 2026-11-22]
