# ADR 0022: A build with more crates reuses the binary through one trait

Status: accepted (2026-11-23). Makes ADR 0008 concrete for the binary.

`decuma_server::Build` describes a build: its Commands and queries, its feature flags, its migrations, how it opens the installation (App plus routes beyond the generated ones, such as an inbound webhook that must check a provider's signature over the raw body, and for `decuma dev` the dev-only inspection of its fakes), and its background jobs. The open binary is `decuma_server::run(&Open)`; another build calls `run` with its own implementation from its own `main`, so `serve`, `dev`, `migrate`, `mcp`, `login`, `logout`, `regelwerk-pruefen` and the generated subcommands are the same in every build. Migrations of further crates use version numbers from 1001 on and are merged with the open ones by `decuma_store::migrator`.

`Actor::System` is the installation itself: scheduled jobs and verified provider webhooks. No REST credential yields it; the shipped policy allows it, and a Command marked "human Inhaber only" still refuses it.
