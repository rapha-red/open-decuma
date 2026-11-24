# Self-hosting

An installation is one stateless binary (`decuma`, with the web app and the rule data embedded), one PostgreSQL 16 database and one place for Belege (a directory or an S3-compatible bucket). It calls no service of the maintainer.

## Requirements

- PostgreSQL 16.
- A directory on persistent storage for the Belegablage, or any S3-compatible storage.
- To build: Rust (stable, edition 2024) and Node.js 22; or Docker with Compose 2.23 or later.
- A reverse proxy with TLS in front of the server (the session cookie is `Secure`).
- Optional: an SMTP server for confirmation and password-reset mails.

## With Docker Compose

`compose.yaml` in the repository root runs PostgreSQL, applies the migrations and starts the server with Belege on a volume.

```sh
cat > .env <<'EOF'
POSTGRES_PASSWORD=<random>
DECUMA_OWNER_PASSWORD=<random>
DECUMA_APP_PASSWORD=<random>
DECUMA_PUBLIC_URL=https://decuma.example.com
EOF
docker compose up -d --build
curl -fsS http://127.0.0.1:8080/health
```

Passwords must not contain a single quote. The roles are created when the database volume is new; changing a password later is `alter role ... password ...` in `psql`. The server listens on `127.0.0.1:8080` (`DECUMA_PORT` changes the port); point the reverse proxy there. Open the app, register an Account, then create a Mandant. Without SMTP the confirmation link is written to the log (`docker compose logs decuma`).

## Without Docker

```sh
(cd app && npm ci && npm run build)
DECUMA_REQUIRE_APP=1 cargo build --release -p decuma-server   # target/release/decuma
```

Create the roles once per cluster as a superuser (ADR 0016):

```sql
create role decuma_owner login password '...';
create role decuma_app login nosuperuser nobypassrls password '...';
create role decuma_deletion nologin nosuperuser nobypassrls;
grant decuma_deletion to decuma_owner;
create database decuma owner decuma_owner;
```

Then, on every install and upgrade:

```sh
DECUMA_OWNER_DATABASE_URL=postgres://decuma_owner:...@localhost/decuma decuma migrate
DECUMA_DATABASE_URL=postgres://decuma_app:...@localhost/decuma DECUMA_ABLAGE=file:/var/lib/decuma/ablage decuma serve
```

`migrate` runs as the owner of the schema; `serve` runs as `decuma_app`, which owns nothing and cannot bypass row-level security. Never run `serve` as the owner or a superuser.

## Configuration

Everything comes from the environment.

| Variable | Used by | Meaning |
|---|---|---|
| `DECUMA_OWNER_DATABASE_URL` | `migrate` | Connection as `decuma_owner` |
| `DECUMA_DATABASE_URL` | `serve` | Connection as `decuma_app` |
| `DECUMA_ABLAGE` | `serve` | Belegablage: `file:/absolute/path` or `s3://bucket` (required) |
| `AWS_ACCESS_KEY_ID`, `AWS_SECRET_ACCESS_KEY`, `AWS_REGION`, `AWS_ENDPOINT_URL`, `AWS_ALLOW_HTTP`, `AWS_VIRTUAL_HOSTED_STYLE_REQUEST` | `serve` | S3 settings, only with `s3://` (path-style requests unless the last is `true`) |
| `DECUMA_LISTEN` | `serve` | Address and port, default `127.0.0.1:8080` |
| `DECUMA_PUBLIC_URL` | `serve` | Address users reach, used in mailed links; default the listen address |
| `DECUMA_SMTP_HOST`, `DECUMA_SMTP_PORT`, `DECUMA_SMTP_ENCRYPTION` (`starttls` default, `tls`, `none`), `DECUMA_SMTP_USER`, `DECUMA_SMTP_PASSWORD`, `DECUMA_SMTP_FROM` | `serve` | Outgoing mail; `DECUMA_SMTP_FROM` is required with a host. Without a host, links go to the log |
| `DECUMA_GEHEIMNIS_SCHLUESSEL` | `serve` | 32 random bytes, base64url (`openssl rand -base64 32 \| tr '+/' '-_'`): the key the instance encrypts stored secrets with (webhook signing secrets). Without it, creating a webhook is refused with a FIX message. Keep it in the password manager: secrets stored with it cannot be read without it. The Mandant export leaves these secrets out |
| `DECUMA_WEBHOOK_ERLAUBTE_NETZE` | `serve` | Comma-separated CIDR of internal networks a webhook may reach (default none: only public addresses) |
| `DECUMA_EMAIL_EMPFANG`, `DECUMA_EMAIL_DOMAIN`, `DECUMA_EMAIL_MAX_MB`, `DECUMA_EMAIL_AUTHSERV_ID` | `serve` | The receiver for Belege by e-mail: listen address (such as `0.0.0.0:25`), the receiving domain (an MX record points to this host), size limit (default 30). Off when unset. With a relay in front that checks SPF, DKIM and DMARC, its authserv-id: only then a mail counts as authenticated and a Regel may book its Belege alone |
| `DECUMA_VAPID_PRIVATE_KEY`, `DECUMA_VAPID_SUBJECT` | `serve` with the flag `web_push` | Web push through the browser vendor's push service: base64url of a P-256 PKCS#8 key and `mailto:` of the operator |
| `DECUMA_TEAM_MAX` | `serve` | Ceiling of persons per Mandant (unset: none) |
| `DECUMA_BESTAETIGUNG_MINUTEN`, `DECUMA_RESET_MINUTEN` | `serve` | Validity of confirmation (default 1440) and reset links (default 60) |
| `DECUMA_LINK_AGB`, `DECUMA_LINK_DATENSCHUTZ`, `DECUMA_LINK_IMPRESSUM` | `serve` | Links to the operator's terms, privacy notice and imprint, shown in the app |
| `DECUMA_ZEITZONE` | `serve` | IANA time zone of the days the law means, default `Europe/Berlin` |
| `DECUMA_BELEG_TYPEN`, `DECUMA_BELEG_MAX_MB`, `DECUMA_BELEG_MAX_SEITEN` | `serve` | Accepted media types (comma-separated), size limit (default 25) and page limit (default 20) per Beleg |
| `DECUMA_FLAGS` | `serve` | Feature flags that are on, comma-separated (ADR 0015) |

## Backups

The state is the database and the Belegablage; back up both, at the same time, and keep them as long as the retention periods of the books require.

```sh
docker compose exec -T db pg_dump -U postgres -Fc decuma > decuma-$(date +%F).dump
docker compose exec -T decuma tar -czf - -C /var/lib/decuma/ablage . > ablage-$(date +%F).tgz
```

Restore into a new installation whose roles and empty database exist: `pg_restore -U postgres -d decuma decuma-....dump` (keep the owners: the deletion function must stay owned by `decuma_deletion`), unpack the archive into the Ablage (`tar -xzf - -C /var/lib/decuma/ablage`), then `migrate` and `serve`. Belege are never changed after they arrive, so the Ablage can also be copied incrementally (`rsync`). Test a restore before you rely on it.

## TLS

Any reverse proxy works. For example Caddy, which obtains certificates itself:

```
decuma.example.com {
	reverse_proxy 127.0.0.1:8080
}
```

## Upgrade

Back up first. Then `git pull && docker compose up -d --build`: the `migrate` service applies new migrations before the server starts. Without Docker: build, `decuma migrate`, restart `decuma serve`. Migrations only go forward; a downgrade is a restore of the backup.

## Verification

What is tested before a release, which official checks have run and which have not: `docs/verification.md`.
