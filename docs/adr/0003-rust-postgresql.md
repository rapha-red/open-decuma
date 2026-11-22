# ADR 0003: Rust and PostgreSQL in every tier

Status: accepted (2026-11-22).

One backend language and one database for the self-hosted and the hosted product: Rust, and PostgreSQL also for a single self-hosted Mandant. Rust gives a single small binary, memory safety and low cost per customer; PostgreSQL gives row-level security, transactional outbox and job queue, and one behaviour to test.

Considered: Go or TypeScript for contributor reach; SQLite for single-company self-hosting. A second database path would double the test surface of exactly the parts that must be correct (immutability, isolation), so there is none.
