# ADR 0046: Remote MCP over Streamable HTTP and OAuth for connected apps

Status: accepted (2026-11-25).

AI apps with custom connectors (Claude, ChatGPT, others) reach MCP servers over the internet, not over standard input. An installation therefore serves the MCP tools at `/mcp`, and lets a person connect such an app without copying a key.

## Decision

**Transport.** `/mcp` speaks MCP Streamable HTTP as revision 2026-07-28 defines it (one JSON-RPC request or notification per POST, answered with one JSON object; notifications 202; GET and DELETE 405; no sessions; `MCP-Protocol-Version`, `Mcp-Method` and `Mcp-Name` must match the body, else 400 `HeaderMismatch`; `server/discover`). Requests of the handshake revisions 2025-11-25, 2025-06-18 and 2025-03-26 (`initialize`, no `_meta`) are served too, statelessly, since the connectors of the large apps still speak them (sources below). The tools, the Begründung rule and the refusals are the ones of `decuma mcp` (crate decuma-mcp, one `handle` for both transports); a call runs in process through the executor with the caller's Actor, like a REST call. Off unless `DECUMA_MCP` is `an` or `oauth`.

**A smaller tool list.** `/mcp?areas=books,bank` keeps the tools of the named areas and of core in `tools/list` (one area per Command, crates/decuma-commands/src/area.rs). The filter comes after the policy's list and never adds a tool; which tool a `tools/call` may run does not depend on it, so an area is a size and no right. An unknown name refuses every request of the connection (400, invalid params, after the credential) with the valid ones, so a wrong address shows at once. The query is no part of the OAuth `resource`.

**What a program never does over MCP.** A Command marked human-only and a Command that needs the second factor (ADR 0036) is not offered as a tool and answers `needs_human` with a next step when called anyway. A session token is no MCP credential: whoever acts over MCP is a program.

**Credentials.** An API-Schlüssel (`dk.`), or the access token of a connected app (`do.`). The access token is accepted only at `/mcp` (audience: the resource `<DECUMA_PUBLIC_URL>/mcp`), never by the REST API.

**Authorization server** (`DECUMA_MCP=oauth`). The installation is its own OAuth 2.1 authorization server, because it already has the persons, the second factor and the sessions:

- Discovery: protected resource metadata (RFC 9728) at `/.well-known/oauth-protected-resource[/mcp]`, named in the `WWW-Authenticate` header of every 401; authorization server metadata (RFC 8414) at `/.well-known/oauth-authorization-server` with `code_challenge_methods_supported: [S256]`, `client_id_metadata_document_supported: true`, `token_endpoint_auth_methods_supported: [none]`, `authorization_response_iss_parameter_supported: true`.
- Clients: a Client ID Metadata Document (an https URL as `client_id`, preferred by the specification), fetched through the same outbound check as webhooks; or dynamic client registration (RFC 7591, deprecated by 2026-07-28 but still the fallback of the large apps). Public clients only. Redirect addresses: exact match, except a loopback address of a native app, which matches on any port (RFC 8252 section 7.3).
- Flow: authorization code with PKCE S256 (required), `state` passed through, `iss` in the response (RFC 9207), `resource` checked when given (RFC 8707). `/oauth/authorize` checks the request and hands it to the consent screen of the app (`#/verbinden`); sign-in happens there as everywhere, with the second factor when the Account has one.
- Consent (`oauth.zustimmen`): critical like `api_schluessel.anlegen` (ADR 0036): a person only, the second factor required (set up at this moment if missing), a team member within their capabilities. The person picks one Mandant and the Freigabeklassen, at most those the app asked for in `scope` (`lesen` plus one scope per Freigabeklasse; never `filing`). The grant is an API-Schlüssel of that person for that Mandant with those classes and the app's `client_id` (without a class it only reads, like every key: ADR 0047): the same Freigaberichtlinie, the Verlauf names it as actor, it ends with the person's Zugriff, and Konto > Schnittstellen lists it ("verbundene App") and revokes it.
- Tokens: code 5 minutes, single use; access token 60 minutes; refresh token 30 days, rotated on every use. All stored as SHA-256 of a 244-bit secret in `oauth_token`, a Mandant table under row-level security. A code or refresh token used a second time revokes the whole connection. `/oauth/revoke` (RFC 7009) revokes the connection for either token.

## Threat model

| Threat | Countermeasure |
|---|---|
| Stolen authorization code | PKCE S256 required; the code is bound to client_id and redirect_uri, valid 5 minutes, single use; reuse revokes the connection |
| Redirect to an attacker | Exact redirect match against the client's registration or metadata document; an unknown client or redirect is answered on the authorization server, never redirected; loopback only for http |
| Malicious local program on a loopback redirect | Consent screen names the redirect host and warns when only a program on this computer receives the answer |
| Consent without the person | Sign-in with the second factor; consent requires the second factor; the request carries no session (CSRF: the app's calls need its own header, ADR 0036) |
| Stolen access token | 60 minutes, only at `/mcp`, only for one Mandant and the chosen classes; filing and second-factor Commands never; revocable |
| Stolen refresh token | Rotation with reuse detection (a second use revokes); revocable; ends with the person's Zugriff |
| Token for Mandant A used on B | The Mandant id is part of the token and the lookup runs under row-level security of that Mandant; a mixed token is unknown |
| Database read | Only hashes of codes and tokens are stored |
| SSRF through a Client ID Metadata Document | The webhook outbound check: public addresses only (or networks the operator allows), resolved once and pinned, no redirects, 5 seconds, 64 KB |
| Registration spam (unauthenticated RFC 7591) | Rows hold name and redirect addresses only; the generic rate limit per address applies once it covers `/oauth/register` (open point) |
| DNS rebinding of a local install | `/mcp` refuses a request whose `Origin` is not the installation's own |
| Confused deputy, token passthrough | The server accepts only its own tokens and never forwards a token |

## Open points

1. Rate limits: the generic rate limiter (ticket R1-03) counts calls with a `dk.` token under `/v1/`; it should count `/mcp` per token (`dk.` and `do.`) and `/oauth/register` and `/oauth/token` per address.
2. Registered clients are never deleted; a sweep of clients without a connection after some days is cheap once needed.
3. Server-sent progress (SSE answers) and `subscriptions/listen` are not offered; every answer is one JSON object.

## Sources (retrieved 2026-11-25)

- MCP specification 2026-07-28: https://modelcontextprotocol.io/specification/2026-07-28/basic/transports/streamable-http, .../basic/versioning, .../basic/authorization, .../basic/authorization/client-registration, .../basic/authorization/authorization-server-discovery, .../server/discover
- Claude connectors, authentication: https://claude.com/docs/connectors/building/authentication (DCR and CIMD by default, static bearer headers in beta only, PKCE S256, callback `https://claude.ai/api/mcp/auth_callback`, loopback redirects of Claude Code on any port, auth specifications 2025-03-26 to 2025-11-25)
- ChatGPT developer mode: https://developers.openai.com/api/docs/guides/developer-mode (SSE and streaming HTTP; OAuth, no authentication, or mixed; no API-key header)
