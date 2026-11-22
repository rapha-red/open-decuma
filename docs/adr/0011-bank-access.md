# ADR 0011: Bank ladder; no bank credentials on a server run for others

Status: accepted (2026-11-22).

Bank data arrives over a ladder: file import (CAMT.053, MT940, CSV with mapping profiles), a FinTS client inside a self-hosted installation, and a local bridge program built from the same open code that runs on the user's machine and pushes transactions to the server. A hosted operator can add a licensed aggregator whose direct customer is the user. A server operated for other people never receives online-banking credentials.

Reason: retrieving account data with a customer's credentials as a service is a regulated payment service; software run solely by the account holder is not. The ladder keeps every tier usable without the operator needing that licence. Sources are collected in the hosted product's research notes and move to the knowledge base before the feature is built.
