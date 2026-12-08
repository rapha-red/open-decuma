---
title: Installation
description: OpenDecuma selbst betreiben, ein Binary, PostgreSQL und ein Ort für Belege, mit Docker Compose in einem Befehl eingerichtet oder von Hand.
---

Eine Installation besteht aus einem zustandslosen Binary (`decuma`, mit eingebetteter Web-App und den Regeldaten), einer PostgreSQL-16-Datenbank und einem Ort für Belege (ein Verzeichnis oder ein S3-kompatibler Bucket). Sie ruft keinen Dienst des Maintainers auf.

## Voraussetzungen

- Eine Linux-Maschine (oder macOS, oder Windows mit WSL 2) mit Docker und Compose 2.23 oder neuer, `curl`, 3 GB Arbeitsspeicher und 6 GB freiem Platz für den ersten Build. Sonst nichts: kein Konto irgendwo, kein Dienst des Maintainers.
- Für den Zugriff über diese Maschine hinaus: ein HTTPS-Reverse-Proxy (Caddy, nginx) davor, oder das Heimnetz über einfaches http.
- Optional: ein SMTP-Server für Bestätigungs- und Passwort-Mails. Ohne ihn gibt der Server Einmal-Links im Terminal aus (siehe „Ohne SMTP“).

## Einrichtung

```sh
git clone https://github.com/rapha-red/open-decuma decuma && cd decuma
sh deploy/setup.sh
```

Das Setup prüft zuerst die Maschine und ändert nichts, bevor alle Prüfungen bestanden sind. Jedes Problem ist eine Zeile, die sagt, was zu tun ist:

```
Checking this machine...
  ok    folder: /srv/decuma
  ok    Docker: 28.3.0, with Compose 2.39.1
  ok    memory: 15 GB
  FIX   Port 8080 is already in use on this machine. Stop what uses it, or choose another one with --port 8081, then run this again.
```

Dann stellt es vier Fragen; Enter übernimmt den Vorschlag in Klammern:

| Frage | Vorschlag | Auswahl |
|---|---|---|
| Zugang | `lokal` | `lokal`: nur diese Maschine, unter http://127.0.0.1:8080. `heimnetz`: jedes Gerät deines Heimnetzes, über einfaches http, unter der privaten Adresse dieser Maschine. `domain`: deine eigene Domain hinter einem HTTPS-Reverse-Proxy, den du betreibst (das Setup gibt das Caddyfile aus). |
| Zeitzone | `Europe/Berlin` | Die Tage, die das Gesetz meint: Fristen, Datum der Belege. |
| Belegablage | `ordner` | `ordner`: ein Docker-Volume auf dieser Maschine (`<project>_ablage`, kein Ordner deiner Wahl; siehe „Ablage in einem Ordner des Hosts“). `s3`: ein S3-kompatibler Bucket (Endpoint, Region, Key, Secret). |
| SMTP | `skip` | `skip`, oder Host, Port, Verschlüsselung, Benutzer und Absenderadresse. |
| Belege per E-Mail | `skip` | `skip`, oder die Domain, die sie empfängt (ihr MX-Record zeigt auf diese Maschine), und der Port auf dieser Maschine (Vorschlag 25). |

Es schreibt `.env` (nur für dich lesbar; Zeilen, die du ergänzt, bleiben), erzeugt die Datenbank-Passwörter und den Schlüssel für gespeicherte Geheimnisse (`DECUMA_SECRET_KEY`), baut das Image (der erste Build kompiliert aus dem Quelltext und dauert 10 bis 30 Minuten), startet PostgreSQL und den Server, wartet, bis der Server antwortet, und endet mit dem Einmal-Link, der das erste Konto anlegt:

```
To create the first account, open this one-time link in your browser. Anyone who has it can use it, once:
  Einrichtungscode   7KQ2-M9XD-H4TP   works once, until 11:14 (Europe/Berlin)
  Link               http://127.0.0.1:8080/#/einrichtung?code=7KQ2M9XDH4TP
```

Der Link wird nur ausgegeben, wenn die Ausgabe ein Terminal ist; in einem Log könnte jeder, der es liest, das Konto anlegen. Sonst, und immer wenn du einen neuen brauchst (er gilt 10 Minuten und einmal):

```sh
docker compose exec decuma decuma setup-link
```

Die Seite hinter dem Link legt das erste Konto an (E-Mail und Passwort; keine Bestätigungs-Mail, der Link beweist, dass du den Server hast), bietet den zweiten Faktor an und geht weiter mit deinem ersten Mandanten. Der zweite Faktor kann warten; Decuma fragt vor einer Freigabe, einer Passwortänderung, einem neuen API-Schlüssel oder einer Löschung danach.

`sh deploy/setup.sh` noch einmal repariert die Installation: Es behält deine Antworten als Vorschläge, deine Passwörter und deine Daten. Flags beantworten jede Frage für Skripte (`sh deploy/setup.sh --help`), zum Beispiel:

```sh
sh deploy/setup.sh --ja --zugang domain --domain decuma.example.com --smtp skip
```

`--check` prüft nur die Maschine. Bewahre `.env` bei deinen Backups auf: Ohne ihre Passwörter lässt sich die Datenbank nicht öffnen.

### Eine zweite Installation auf derselben Maschine

Compose stellt Volumes und Containern den Projektnamen voran. Das Setup schreibt ihn als `COMPOSE_PROJECT_NAME` in `.env`: der Ordnername für eine neue Installation (`decuma` für den Clone oben), `decuma` für eine Installation von vor dieser Zeile, oder `--projekt NAME`. Eine zweite Installation kommt in einen anderen Ordner (oder bekommt `--projekt decuma2`) und einen anderen Port (`--port 8081`); ihr `--check` sieht dann nur ihre eigenen Volumes. Jeder `docker compose`-Befehl in einem Ordner wirkt auf die Installation dieses Ordners.

### Ablage in einem Ordner des Hosts

Mit `ordner` liegen die Belege im Docker-Volume `<project>_ablage` (unter Dockers eigenem Verzeichnis, `docker volume inspect <project>_ablage`). Um sie in einem Ordner deiner Wahl zu halten, binde ihn vor dem ersten Start in `compose.override.yaml` neben `compose.yaml` ein (Compose liest sie von selbst) und mach ihn für den Benutzer des Servers (uid 10001) beschreibbar:

```yaml
services:
  decuma:
    volumes:
      - /srv/decuma/ablage:/var/lib/decuma/ablage
```

```sh
sudo mkdir -p /srv/decuma/ablage && sudo chown 10001 /srv/decuma/ablage
```

Eine bestehende Ablage umziehen: stoppen (`docker compose stop decuma`), den Inhalt des Volumes in den Ordner kopieren (`docker compose run --rm --no-deps -v /srv/decuma/ablage:/ziel --entrypoint sh decuma -c 'cp -a /var/lib/decuma/ablage/. /ziel/'`), das Override ergänzen, `docker compose up -d`.

### Belege per E-Mail

Der Empfänger ist aus, bis `DECUMA_EMAIL_INBOUND` gesetzt ist. Der Server läuft als Benutzer ohne Rechte und lauscht deshalb im Container auf 2525; `deploy/compose.email.yaml` veröffentlicht ihn auf Port 25 dieser Maschine (`DECUMA_EMAIL_PORT`, `DECUMA_EMAIL_BIND`). Das Setup schreibt diese Zeilen, wenn du eine Domain angibst; von Hand:

```sh
COMPOSE_FILE=compose.yaml:deploy/compose.email.yaml
DECUMA_EMAIL_INBOUND=0.0.0.0:2525
DECUMA_EMAIL_DOMAIN=belege.example.com
```

Die Domain braucht einen MX-Record auf diese Maschine, und Port 25 muss erreichbar sein (viele Heim- und Cloud-Anbieter sperren ihn; dann setz ein Relay davor und `DECUMA_EMAIL_AUTHSERV_ID`).

### Belege lesen und entscheiden

Der offene Build bringt keinen Modell-Anbieter mit und liest keinen Beleg von selbst (ADR 0049): Jeder Beleg wird erfasst, indem seine Zeilen eingetippt werden (oder von einem Agent, der ihn liest), und eine E-Rechnung wird aus ihrer Struktur gelesen. Für einen eigenen Lese- oder Entscheidungsschritt implementierst du seinen Port oder betreibst einen Dienst mit dem SDK: [Ports und Hooks](/docs/entwickler/ports-hooks).

## CLI und MCP gegen eine Compose-Installation

Das Image enthält dasselbe `decuma`-Binary als CLI und als MCP-Server. Beide sprechen mit der REST API und brauchen einen API-Schlüssel (oder eine Session).

**Reihenfolge für einen Agent.** Agent-Arbeit läuft nie unter der Session der Person: Das Command-Log würde die Person als Akteur zeigen. Stattdessen macht die Person, angemeldet in der App:

1. den zweiten Faktor einrichten (Konto > Du > Sicherheit); ein neuer API-Schlüssel braucht ihn,
2. einen API-Schlüssel für den Mandanten anlegen, mit den Freigabeklassen, die der Agent braucht (Konto > Automatisierung > Schnittstellen, oder `api_key.create`; ein Schlüssel ohne Freigabeklasse liest nur); das Token wird einmal angezeigt,
3. das Token dem Agent als `DECUMA_API_KEY` geben. Jeder Schreibvorgang des Agents wird mit dem Schlüssel als Akteur protokolliert; die Freigabe einer Meldung bleibt bei der Person.

**Im Container**, aus dem Ordner der Installation:

```sh
docker compose exec -e DECUMA_API_KEY decuma decuma mandant.get
docker compose exec -T -e DECUMA_API_KEY decuma decuma master_data.set_from --payload-file /dev/stdin < payload.json
```

`-e DECUMA_API_KEY` reicht die Variable deiner Shell durch. `decuma login` funktioniert im Container nicht (sein Benutzer hat kein Home-Verzeichnis für eine Session); nimm den Schlüssel. Eine Datei des Hosts ist im Container nicht sichtbar: Leite sie durch (`--payload-file /dev/stdin`) oder nimm das Binary auf dem Host.

**Auf dem Host**, mit dem Binary aus dem Image kopiert (Linux x86_64 oder arm64, die Architektur des Images):

```sh
docker compose cp decuma:/usr/local/bin/decuma ./decuma
export DECUMA_URL=http://127.0.0.1:8080 DECUMA_API_KEY=<token>
./decuma mandant.get
./decuma file.store --media-type application/pdf --content @rechnung.pdf    # Upload über einen Pfad
./decuma download <hash> --to kopie.pdf                                  # Download in einen Pfad
./decuma mcp                                                                  # MCP über stdin/stdout
```

`decuma <command> --help` nennt jedes Feld mit seinen erlaubten Werten, die verschachtelten Felder und welche Pflicht sind; die Exit-Codes stehen am Ende. Ein MCP-Client startet `decuma mcp` mit `DECUMA_URL` und `DECUMA_API_KEY` in seiner Umgebung.

### Remote-MCP über HTTPS (KI-Apps mit eigenen Connectors)

Mit `DECUMA_MCP=an` beantwortet der Server MCP über Streamable HTTP unter `<DECUMA_PUBLIC_URL>/mcp`: dieselben Tools, dieselbe Freigaberichtlinie und dieselben Ablehnungen wie `decuma mcp`, ohne lokales Binary. Standardmäßig aus (unter `decuma dev` mit API-Schlüssel an). Protokollrevision 2026-07-28 und für ältere Clients 2025-11-25, 2025-06-18 und 2025-03-26 (keine Sessions, kein Stream auf GET). Betreib es hinter TLS (siehe TLS); der Server lehnt eine Browser-Anfrage von einem anderen Origin ab.

- **Mit API-Schlüssel** (`DECUMA_MCP=an` oder `oauth`): Der Client sendet bei jeder Anfrage `Authorization: Bearer <API-Schlüssel>`. Claude Code: `claude mcp add --transport http decuma https://decuma.example.com/mcp --header "Authorization: Bearer <API-Schlüssel>"`.
- **Mit OAuth** (`DECUMA_MCP=oauth`): Die Installation ist ihr eigener Autorisierungsserver (OAuth 2.1, PKCE S256, Client ID Metadata Documents und dynamische Client-Registrierung, rotierende Refresh-Tokens, Widerruf). Eine App braucht nur die Adresse `https://decuma.example.com/mcp`; die Person meldet sich bei Decuma an (mit zweitem Faktor, wenn eingerichtet), wählt einen Mandanten und was die App darf, und bestätigt mit dem zweiten Faktor. Die Verbindung ist ein API-Schlüssel dieser Person für diesen Mandanten: Er steht unter Konto > Automatisierung > Schnittstellen als „verbundene App“ und wird dort widerrufen. `DECUMA_PUBLIC_URL` muss die https-Adresse sein, die die App erreicht; sie ist Issuer und Resource der Tokens. Claude: Settings > Connectors > Add custom connector, Adresse `https://decuma.example.com/mcp`. ChatGPT (Developer Mode): ein Connector mit dieser Adresse und Authentifizierung OAuth.

**Eine kleinere Tool-Liste.** Jeder Command hat einen Bereich (`access.tools` nennt ihn, `access.commands` nimmt `areas` und antwortet genau diese, core nur, wenn genannt). `/mcp?areas=belege,bank,books` listet die Tools dieser Bereiche und von `core`; ohne `areas` die ganze Liste. Bereiche: core, belege, bank, books, reports, assets, sales, filings, year_end, payroll, company, administration. Sie ändern die Länge der Liste und kein Recht: Ein Schlüssel sieht nur seine eigenen Tools, und ein Aufruf außerhalb der Auswahl wird von der Freigaberichtlinie entschieden wie jeder andere. Ein nächster Schritt kann ein Tool nennen, das nicht gelistet ist: Ruf es mit seinem Namen auf, oder ergänze seinen Bereich (die Instructions der Verbindung sagen das). Eine über OAuth verbundene App kann `areas` ebenfalls in ihrer Adresse tragen.

Auf jedem Weg: Jeder Command braucht eine Begründung (`rationale`) und wird mit dem Schlüssel oder der verbundenen App als Akteur protokolliert; Commands, die nur eine Person ausführen darf (die Freigabe einer Meldung), und Commands, die den zweiten Faktor brauchen, werden über MCP nie ausgeführt und antworten `needs_human`.

### Hinweise für einige Maschinen

- Windows mit WSL 2: Der Zugang `heimnetz` braucht Mirrored Networking (`networkingMode=mirrored` in `%UserProfile%\.wslconfig`, dann `wsl --shutdown`); mit dem Standard-NAT erreichen andere Geräte des Heimnetzes den Port nicht, und die Adresse, die das Setup findet, ist die von WSL.
- Speicherplatz: Das Entfernen des Images (`docker image rm decuma:local`) lässt den Build-Cache von mehreren GB zurück; `docker builder prune` gibt ihn frei.
- Optionale Variablen kommen aus `.env` und aus der Shell, die `docker compose` ausführt: Eine in dieser Shell gesetzte, aber leere Variable (zum Beispiel `AWS_REGION=`) kommt leer beim Server an. Entferne sie, oder starte aus einer frischen Shell.

### Wer sich registrieren darf

Neue Personen kommen über eine Einladung vom Inhaber eines Mandanten dazu (Konto > Team); die Registrierung ist geschlossen (`DECUMA_REGISTRATION=geschlossen`, Standard des offenen Builds). Mit `DECUMA_REGISTRATION=offen` in `.env` kann sich jeder registrieren, der die Instanz erreicht; ohne SMTP gilt ein solches Konto sofort als bestätigt, weil keine Mail es bestätigen könnte.

### Ohne SMTP

- Einladungen: Konto > Team gibt dir den Link, den du selbst weitergibst.
- Ein vergessenes Passwort: Die Person gibt ihre E-Mail-Adresse und einen der Wiederherstellungscodes des zweiten Faktors ein, oder der Betreiber erzeugt einen Einmal-Link zum Zurücksetzen (nur in ein Terminal ausgegeben; zweiter Faktor und Wiederherstellungscodes bleiben):

```sh
docker compose exec decuma decuma reset-access erika@example.com
```

## Von Hand mit Docker Compose

`compose.yaml` startet PostgreSQL, wendet die Migrationen an und startet den Server mit den Belegen auf einem Volume. Ohne das Setup schreibst du `.env` selbst:

```sh
umask 077
cat > .env <<'EOF2'
POSTGRES_PASSWORD=<random>
DECUMA_OWNER_PASSWORD=<random>
DECUMA_APP_PASSWORD=<random>
DECUMA_PUBLIC_URL=https://decuma.example.com
EOF2
docker compose up -d --build
curl -fsS http://127.0.0.1:8080/health
docker compose exec decuma decuma setup-link
```

Passwörter dürfen kein einfaches Anführungszeichen enthalten. Die Rollen werden angelegt, wenn das Datenbank-Volume neu ist; ein Passwort später ändern ist `alter role ... password ...` in `psql`. Der Server lauscht auf `127.0.0.1:8080` (`DECUMA_BIND` und `DECUMA_PORT` ändern Adresse und Port); richte den Reverse Proxy dorthin. `DECUMA_PUBLIC_URL` muss https sein, außer es ist eine Adresse dieser Maschine oder des Heimnetzes: `serve` lehnt einfaches http auf einer öffentlichen Adresse ab. Optionale Variablen (`DECUMA_TIME_ZONE`, `DECUMA_STORAGE`, `AWS_*`, `DECUMA_SMTP_*`, `DECUMA_EMAIL_*`, `DECUMA_REGISTRATION`, `DECUMA_FLAGS`, `DECUMA_EXCHANGE_RATES_URL`, `DECUMA_KNOWLEDGE_DIR`, `DECUMA_KNOWLEDGE_URL`, `DECUMA_ELSTER_HERSTELLER_ID` und `DECUMA_ELSTER_TESTMERKER` (die eigene ELSTER-Hersteller-ID der Installation, fünf Ziffern, und für Testfälle der Testmerker, geschrieben in den Umschlag des Fragebogen-Datensatzes von `formation.fragebogen_file`; ohne die ID entsteht keine Datei), `DECUMA_LINK_*`, `DECUMA_BUILD_JOBS`) werden dem Server nur übergeben, wenn `.env` sie setzt.

## Ohne Docker

```sh
(cd app && npm ci && npm run build)
DECUMA_REQUIRE_APP=1 cargo build --release -p decuma-server   # target/release/decuma
```

Die Rollen einmal pro Cluster als Superuser anlegen (ADR 0016):

```sql
create role decuma_owner login password '...';
create role decuma_app login nosuperuser nobypassrls password '...';
create role decuma_deletion nologin nosuperuser nobypassrls;
grant decuma_deletion to decuma_owner;
create database decuma owner decuma_owner;
```

Dann bei jeder Installation und jedem Update:

```sh
DECUMA_OWNER_DATABASE_URL=postgres://decuma_owner:...@localhost/decuma decuma migrate
DECUMA_DATABASE_URL=postgres://decuma_app:...@localhost/decuma DECUMA_STORAGE=file:/var/lib/decuma/ablage decuma serve
```

`migrate` läuft als Eigentümer des Schemas; `serve` läuft als `decuma_app`, das nichts besitzt und die Row-Level-Security nicht umgehen kann. `serve`, `setup-link` und `reset-access` starten nicht, wenn ihre Rolle an der Row-Level-Security vorbei lesen kann: ein Superuser, eine Rolle mit BYPASSRLS (auch eine, deren Mitglied sie ist), oder der Eigentümer einer Tabelle (der die Policies abschalten kann). Die Fehlermeldung nennt den Grund; richte `DECUMA_DATABASE_URL` auf `decuma_app` und starte neu. Einen Schalter dagegen gibt es nicht: `decuma dev` und die Tests verbinden sich schon als `decuma_app`. Beide verbinden sich direkt mit PostgreSQL oder über einen Pooler, der eine Verbindung pro Session hält; einer, der sie pro Transaktion oder Statement vergibt (PgBouncer `transaction`), funktioniert nicht: `migrate` hält einen Lock seiner Session, und Statements werden pro Verbindung vorbereitet. Das erste Konto: `decuma setup-link` mit denselben `DECUMA_DATABASE_URL` und `DECUMA_STORAGE` wie `serve`.

## Konfiguration

Alles kommt aus der Umgebung.

| Variable | Genutzt von | Bedeutung |
|---|---|---|
| `DECUMA_OWNER_DATABASE_URL` | `migrate` | Verbindung als `decuma_owner` |
| `DECUMA_RULE_DATA_REPLACE` | `migrate` | `1` ersetzt eingebaute Regeldaten-Versionen, die sich geändert haben, seit eine Installation von vor dem Release sie geladen hat (siehe [Updates](/docs/self-hosting/updates)) |
| `DECUMA_DATABASE_URL` | `serve` | Verbindung als `decuma_app`; ein Superuser, eine BYPASSRLS-Rolle oder ein Tabelleneigentümer wird beim Start abgelehnt |
| `DECUMA_STORAGE` | `serve` | Belegablage: `file:/absoluter/pfad` oder `s3://bucket` (Pflicht) |
| `AWS_ACCESS_KEY_ID`, `AWS_SECRET_ACCESS_KEY`, `AWS_REGION`, `AWS_ENDPOINT_URL`, `AWS_ALLOW_HTTP`, `AWS_VIRTUAL_HOSTED_STYLE_REQUEST` | `serve` | S3-Einstellungen, nur mit `s3://` (Path-Style-Requests, außer die letzte ist `true`) |
| `DECUMA_LISTEN` | `serve` | Adresse und Port, Standard `127.0.0.1:8080` |
| `DECUMA_PUBLIC_URL` | `serve`, `einrichtungslink`, `zugang-zuruecksetzen` | Adresse, die Nutzer erreichen, für Links; Standard die Listen-Adresse. Einfaches http nur auf dieser Maschine oder im Heimnetz; dann ist das Session-Cookie nicht `Secure` |
| `DECUMA_REGISTRATION` | `serve`, `dev` | `geschlossen` (Standard von `serve` im offenen Build: neue Personen per Einladung, das erste Konto per Einrichtungslink) oder `offen` (Standard von `dev`) |
| `DECUMA_SMTP_HOST`, `DECUMA_SMTP_PORT`, `DECUMA_SMTP_ENCRYPTION` (`starttls` Standard, `tls`, `none`), `DECUMA_SMTP_USER`, `DECUMA_SMTP_PASSWORD`, `DECUMA_SMTP_FROM` | `serve` | Ausgehende Mail; `DECUMA_SMTP_FROM` ist mit einem Host Pflicht. Ohne Host gehen Links ins Log, und die App sagt, was stattdessen zu tun ist (siehe „Ohne SMTP“) |
| `DECUMA_SECRET_KEY` | `serve` | 32 Zufallsbytes, base64url (`openssl rand -base64 32 \| tr '+/' '-_'`): der Schlüssel, mit dem die Instanz gespeicherte Geheimnisse verschlüsselt (Signatur-Secrets von Webhooks, ohne SMTP aufbewahrte Einladungslinks). Ohne ihn wird das Anlegen eines Webhooks mit einer FIX-Meldung abgelehnt, und „Link kopieren“ wird nicht angeboten. Bewahre ihn im Passwortmanager auf: Damit gespeicherte Geheimnisse lassen sich ohne ihn nicht lesen. Der Mandanten-Export lässt diese Geheimnisse weg |
| `DECUMA_WEBHOOK_ALLOWED_NETWORKS` | `serve` | Kommagetrennte CIDR interner Netze, die ein Webhook erreichen darf (Standard keine: nur öffentliche Adressen) |
| `DECUMA_EMAIL_INBOUND`, `DECUMA_EMAIL_DOMAIN`, `DECUMA_EMAIL_MAX_MB`, `DECUMA_EMAIL_AUTHSERV_ID` | `serve` | Der Empfänger für Belege per E-Mail: Listen-Adresse (etwa `0.0.0.0:25`), die empfangende Domain (ein MX-Record zeigt auf diesen Host), Größengrenze (Standard 30). Aus, wenn nicht gesetzt. Mit einem Relay davor, das SPF, DKIM und DMARC prüft, dessen authserv-id: Nur dann gilt eine Mail als authentifiziert und eine Regel darf ihre Belege allein buchen |
| `DECUMA_VAPID_PRIVATE_KEY`, `DECUMA_VAPID_SUBJECT` | `serve` mit dem Flag `web_push` | Web-Push über den Push-Dienst des Browser-Herstellers: base64url eines P-256-PKCS#8-Schlüssels und `mailto:` des Betreibers |
| `DECUMA_TEAM_MAX` | `serve` | Obergrenze an Personen pro Mandant (nicht gesetzt: keine) |
| `DECUMA_EXCHANGE_RATES_URL` | `serve`, `dev` | Woher die Euro-Referenzkurse des Tages alle sechs Stunden geholt werden, für ein Bankkonto in einer anderen Währung: nicht gesetzt die Datei der EZB mit den letzten 90 Tagen (`https://www.ecb.europa.eu/stats/eurofxref/eurofxref-hist-90d.xml`) unter `serve` und nichts unter `dev`; jede Adresse, die dasselbe XML liefert; `off` für keine. Ohne sie, oder offline, wird eine Zeile eines Tages ohne Kurs abgelehnt, bis eine Person den Kurs des Tages erfasst (`reference_rate.record`) |
| `DECUMA_KNOWLEDGE_DIR` | `serve`, `dev` | Ein Verzeichnis mit Markdown-Dokumenten (eine veröffentlichte Wissensdatenbank) für Wissen in der Suche: beim Serverstart gelesen und an den Überschriften der Ebenen 2 und 3 geteilt; ein Dokument mit `status: draft` im Front Matter und Abschnitte mit der Überschrift „Offene Punkte“, „Offen“ oder „StB-Frage“ bleiben draußen; symbolische Links werden nicht verfolgt. Nicht gesetzt ist Wissen leer |
| `DECUMA_KNOWLEDGE_URL` | `serve`, `dev` | Die Adresse, unter der die Dokumente von `DECUMA_KNOWLEDGE_DIR` veröffentlicht sind (`<url>/<path>#<anchor>` ist der Link eines Treffers); nicht gesetzt nennt ein Treffer den Pfad und öffnet nichts |
| `DECUMA_EDITION` | `serve` | `selbst` (Standard) oder `gehostet`: Die gehostete Edition nennt ihren Betreiber in Ablehnungen „uns“ |
| `DECUMA_CONFIRMATION_MINUTES`, `DECUMA_RESET_MINUTES` | `serve` | Gültigkeit von Bestätigungs- (Standard 1440) und Reset-Links (Standard 60) |
| `DECUMA_RATE_SIGN_IN`, `_REGISTRIERUNG`, `_RESET`, `_MAIL`, `_KONTAKT`, `_API`, `_OAUTH` | `serve`, `dev` | Rate Limit pro Pfadklasse als `N/MINUTEN` (etwa `10/15`) oder `off`. Nicht gesetzt: kein Limit in dieser Edition; mit `DECUMA_EDITION=gehostet` sind die Standards 10/15, 5/60, 5/60, 10/60, 5/60, 600/1, 20/15. `_API` zählt auch den Remote-MCP-Endpunkt `/mcp`; `_OAUTH` zählt `/oauth/authorize` und `/oauth/register` (nicht `/oauth/token`). Zähler gelten pro Quelladresse (der Peer, oder der letzte Hop von `X-Forwarded-For` von Loopback oder einem vertrauten Proxy, siehe unten), für `_MAIL`, `_KONTAKT` und `_API` pro Session, API-Schlüssel oder App-Token. Ablehnung: `not_allowed`, HTTP 429, `Retry-After`. Die Zähler leben im Prozess |
| `DECUMA_LINK_AGB`, `DECUMA_LINK_DATENSCHUTZ`, `DECUMA_LINK_IMPRESSUM` | `serve` | Links zu AGB, Datenschutzhinweis und Impressum des Betreibers, in der App gezeigt |
| `DECUMA_TIME_ZONE` | `serve` | IANA-Zeitzone der Tage, die das Gesetz meint, Standard `Europe/Berlin` |
| `DECUMA_FORMULARNAME_TAGE` | `serve` | Tage, nach denen ein Formularname des Katalogs (Anträge, Fragebogen) mit der Warnung `formularname_alt` gezeigt wird, Standard `365` |
| `DECUMA_BELEG_TYPES`, `DECUMA_BELEG_MAX_MB`, `DECUMA_BELEG_MAX_PAGES` | `serve` | Angenommene Medientypen (kommagetrennt), Größengrenze (Standard 25) und Seitengrenze (Standard 20) pro Beleg |
| `DECUMA_READ_AGAIN_MAX` | `serve` | Wie oft `beleg.read_again` einen Beleg liest, dessen Lesungen ohne Felder enden, bevor es mit „Daten von Hand erfassen“ ablehnt (Standard 5) |
| `DECUMA_ASKS_PER_MANDANT` | `serve` | Wie viele Lesungen und wie viele Entscheidungen ein Mandant gleichzeitig an einem Modell-Port offen haben darf; eine weitere wartet (Standard 4) |
| `DECUMA_ASKS_TOTAL` | `serve` | Wie viele Fragen an einen Modell-Port gleichzeitig offen sind, über alle Mandanten; eine weitere wartet (Standard 16) |
| `DECUMA_CAPTURE_LIMITS` | `serve`, `dev` | Grenzen der Qualitätsprüfung, die ein Bild bestehen muss, bevor es gelesen wird (ADR 0053), als `key=value`-Paare mit Komma getrennt über den Standards: `min_text_height=10` (Höhe einer Textzeile auf der vorbereiteten Seite, Pixel), `min_sharpness=0.2`, `min_brightness=90` (Papier nach dem Kontrastschritt, 0 bis 255), `max_glare=0.02` (Anteil der Seite), `min_fill=0.3` (Anteil des Bildes); `file.quality_limits` zeigt sie |
| `DECUMA_FLAGS` | `serve` | Eingeschaltete Feature Flags, kommagetrennt (ADR 0015) |
| `DECUMA_MCP` | `serve`, `dev` | Remote-MCP unter `/mcp`: `aus` (Standard von `serve`), `an` (API-Schlüssel; Standard von `dev`), `oauth` (auch über OAuth verbundene Apps; braucht eine https-`DECUMA_PUBLIC_URL`) |
| `DECUMA_BANK` | `serve` | Bankverbindung, standardmäßig aus (ADR 0051): `http` holt Konten und Umsätze von einem Dienst, den du vor deiner Bank betreibst, unter `DECUMA_BANK_URL` mit optionalem `DECUMA_BANK_API_KEY` (Bearer-Token); der JSON-Vertrag steht unter [Ports und Hooks](/docs/entwickler/ports-hooks#der-bank-port). Ohne ihn kommen Bankzeilen per Datei oder Zustellung |
| `DECUMA_BANK_CONSENT` | `serve`, `dev` | Live-Bankzugriff je Mandant über eine Einwilligung, die der Kontoinhaber bei der Bank gibt (ADR 0058), standardmäßig aus: nennt den Anbieter des Consent-Ports. `enable_banking` liest über deine eigene Enable-Banking-Anwendung (ADR 0059; [Ports und Hooks](/docs/entwickler/ports-hooks)); unter `decuma dev` bietet `fake` das Test-Fake (`PUT /dev/bank_consent`); jeder andere Wert verweigert den Start. Braucht `DECUMA_SECRET_KEY` (die Bank-Sessions werden damit gespeichert): ohne ihn startet `serve` nicht |
| `DECUMA_BANK_EB_APP_ID` | `serve`, `dev` | Mit `DECUMA_BANK_CONSENT=enable_banking`: die Application-ID deiner Enable-Banking-Anwendung |
| `DECUMA_BANK_EB_KEY_FILE` | `serve`, `dev` | Mit `DECUMA_BANK_CONSENT=enable_banking`: Pfad des privaten Schlüssels der Anwendung (PEM, PKCS#8 oder PKCS#1), nur für den Benutzer des Servers lesbar (eine Datei, die andere lesen oder Gruppe oder andere schreiben können, stoppt den Start; `0600`, oder `0640` für eine Gruppe des Server-Benutzers); im Container die Datei schreibgeschützt einbinden und ihren Pfad im Container angeben |
| `DECUMA_BANK_SYNC` | `serve`, `dev` | `off` (oder `false`, `0`, beliebige Schreibweise) stoppt das unbeaufsichtigte Lesen der Bankzugänge (siehe „Bankabrufe“); das Lesen von Hand (`bank_connection.sync`) bleibt. Nicht gesetzt, `on`, `true` oder `1`: an; jeder andere Wert stoppt den Start |

## Bankabrufe

Ein Bankzugang (eine Einwilligung, die der Kontoinhaber über einen Anbieter für Live-Bankzugriff bei der Bank gegeben hat, ADR 0058) wird einmal am Tag ohne Anwesende gelesen. `serve` (und `decuma dev`) prüft alle 5 Minuten, welche Bankzugänge fällig sind, und liest sie als Installation, ohne die Header einer Person:

- einmal am Tag, nie früher als 20 Stunden nach dem letzten Versuch (fehlgeschlagene Versuche zählen: die Bank zählt sie auch);
- nach einem Fehler wieder nach 1 Stunde, dann nach 4 Stunden, dann am nächsten Tag; nach einem Rate-Limit des Anbieters oder der Bank nach 6 Stunden;
- ein Bankzugang, dessen Einwilligung abgelaufen ist, wird bei seiner nächsten Prüfung beendet.

Abgerufene Bankumsätze benachrichtigen niemanden und verlangen keine Freigabe; ihre Rückfragen warten im Eingang. Die Personen, die den Mandanten verwalten, erfahren per E-Mail und in der App, sofern sie es nicht abgeschaltet haben, 14 und 7 Tage vor dem Ende einer Einwilligung davon und einmal, nachdem Abrufe an drei Tagen fehlgeschlagen sind; Agents lesen dasselbe als die Events `bank_connection.expiring` und `bank_connection.failing`. Eine Person oder ein Programm liest einen Bankzugang höchstens alle 5 Minuten (`bank_connection.sync`; früher wird mit der Wartezeit abgelehnt). `bank_connection.list` zeigt den letzten Versuch, den letzten Erfolg, die Fehler und den nächsten Versuch.

Mit mehreren Prozessen an einer Datenbank liest jeweils einer (ein Advisory Lock von PostgreSQL; ein Prozess, der endet, gibt ihn frei). `DECUMA_BANK_SYNC=off` schaltet das unbeaufsichtigte Lesen ab, etwa während ein eigener Scheduler `bank_connection.sync` aufruft. Ohne Anbieter für Live-Bankzugriff wird nichts gelesen.

## Meldungen ohne ERiC

Image und Repository enthalten nie ERiC, die offizielle ELSTER-Bibliothek (ADR 0009); `scripts/test.sh selfhost` belegt das für das Image und führt einen REST-Smoke-Test gegen Compose aus. Ohne ERiC wird eine Meldung von Hand übermittelt: Nach der Freigabe zeigt die App das Eingabeblatt mit den freigegebenen Werten, du tippst sie in Mein ELSTER ein und erfasst das Transferticket (`filing.transmit` mit `weg: "von_hand"`, dann `filing.mark_as_transmitted`).

## Meldungen mit ERiC und eigenem Zertifikat

Standardmäßig aus (ADR 0055). Es braucht einen Linux-x86_64-Host und zwei Dinge, die nur du bekommen kannst:

1. **Deine eigene Hersteller-ID.** Registriere dich als Softwareentwickler bei ELSTER (<https://www.elster.de/eportal/infoseite/entwickler>). Die Nummer gehört dir: Das Projekt hat keine zum Teilen, und Testübermittlungen brauchen sie auch.
2. **Die Bibliothek.** Akzeptiere ihre Lizenz im Entwicklerbereich und lade dort das Linux-x86_64-Paket herunter. Entpacke es außerhalb jedes Repositorys und Images, im Besitz von root und lesbar für den Benutzer des Workers. Nie eine Beta verwenden. Senden, auch Testübermittlungen, braucht Release 45 oder neuer (das, mit dem dieses Produkt geprüft ist; die Steuerverwaltung nimmt seit dem 27. April 2026 Release 43, ein älteres lehnt ihr Server ab), alle Plugins und Bibliotheken aus einem Paket; schau regelmäßig in den Entwicklerbereich, jeden April steigt das Minimum.

   **Ein neues Formularjahr.** Der Datensatz einer Voranmeldung folgt dem Jahr ihres Zeitraums: ein Dezember, der im Januar gesendet wird, bleibt beim alten Jahr. Die Voranmeldung 2027 (Datensatz `UStVA_2027`) braucht Release 45.2 oder neuer; dieses Produkt ist mit 45.2.6.0 geprüft und erstellt eine Voranmeldung 2027 ab dem 1. Februar 2027. Entpacke jedes Release in ein eigenes Verzeichnis neben dem laufenden (zum Beispiel `/opt/eric/45.2.6.0`), richte `DECUMA_ERIC_HOME` darauf, starte Worker und Server neu und übermittle dann je einen Testfall für Januar des neuen Jahres und für Dezember des alten. Behalte das alte Verzeichnis, bis beide gelingen.

| Variable | Bedeutung |
|---|---|
| `DECUMA_FLAGS` | `eric` ergänzen. Das Einschalten fügt den Erklärenden dem Freigegebenen hinzu: Eine vorher erteilte Freigabe verfällt und wird neu erteilt |
| `DECUMA_ERIC_HOME` | absoluter Pfad des Verzeichnisses mit `lib/libericapi.so`, wie der Worker es sieht |
| `DECUMA_ELSTER_HERSTELLER_ID` | deine Nummer, fünf Ziffern; ein Geheimnis des Betreibers (Umgebung oder Secret-Datei des Servers, nie in einem Repository). Der Server gibt sie dem Worker mit jeder Anfrage |
| `DECUMA_ERIC_MODE` | `test` (Standard: Jede Übermittlung trägt den Testmerker und wird beim Eingang gelöscht, nichts wird eingereicht) oder `live`; der Worker hat seine eigene Kopie des Schalters |
| `DECUMA_ERIC_JOURNAL` | absoluter Pfad des Journals, ein Verzeichnis des Server-Benutzers; Pflicht für `live` (unten, „Das Journal“) |
| `DECUMA_ERIC_NOTICE_URL` | wo du den Datenschutzhinweis und das DSGVO-Schreiben der Steuerverwaltung aus der Lizenz veröffentlichst; vorher kann niemand ein Zertifikat speichern |
| `DECUMA_ERIC_WORKER` | absoluter Pfad von `decuma-eric-worker` oder deinem Wrapper (Standard: neben `decuma`; das Image hat ihn), oder `unix:<path>` eines Sockets (unten) |
| `DECUMA_SECRET_KEY` | Pflicht: Er verschlüsselt die Zertifikate und PINs |

Beginne mit `test`, übermittle einmal, stelle dann auf `live` um und starte neu. `elster.status` listet die Pflichten der Lizenz und was fehlt. Das Ende des Zertifikats wird beim Speichern gelesen; ein abgelaufenes wird abgelehnt, bevor eine Freigabe erbeten wird. Eine Übermittlung mit unbekanntem Ausgang wird nie wiederholt: Schau in Mein ELSTER nach und erfasse, was du gefunden hast (`filing.resolve_attempt`, zehn Minuten nach ihrem Start). `SIGTERM` lässt eine laufende Übermittlung bis zu ihrer Antwort kommen (höchstens fünf Minuten): Gib dem Dienst so lange, bevor er beendet wird.

Die Nummer: Sie wird in jedem Text, den die Bibliothek antwortet, maskiert und einem Mandanten nie gezeigt. Das Protokoll-PDF wird Byte für Byte als Nachweis des Mandanten aufbewahrt; der Worker liest jeden Stream davon, bevor er es übergibt: die Ziffern von allem Gezeigten, der Reihe nach (gleich in welcher String-Form, mit welchen Zeichen drumherum oder über welche Operatoren verteilt), und hält es nur zurück, wenn die Nummer dort öfter vorkommt als in den Ziffern des freigegebenen Datensatzes (eine PLZ oder eine Gruppe der Steuernummer gleich der Nummer sind eigene Daten des Mandanten); ein Stream mit einem anderen Filter als FlateDecode, oder einer, den er nicht entpacken kann, hält es auch zurück. Dann bekommt der Mandant statt des PDF einen Hinweis, mit dem Transferticket als Nachweis der Übermittlung (Befund `protocol_withheld`). Der Vorschaudruck von Release 45 zeigt keine (`scripts/orakel/eric-protokoll-pruefen.py`, Stufe 3). Sie wird nie protokolliert.

### Der Worker unter eigenem Benutzer

Der Worker braucht eine ausgehende Verbindung zu `datenannahme.elster.de:443` nur in `send`, die Bibliothek und ein temporäres Verzeichnis; sonst nichts. Bevor die Bibliothek geladen wird, schränkt sich der Worker mit Landlock ein (Linux 5.13 und neuer): Er liest die Bibliothek, `/usr`, `/lib` und von `/etc` nur, was TLS und der Resolver brauchen (`resolv.conf`, `hosts`, `nsswitch.conf`, `ssl/certs` und dergleichen), schreibt nur sein Log-Verzeichnis, legt nirgends einen Socket an und verfolgt keinen Prozess außer sich selbst; ab Linux 6.7 verbindet er sich über TCP nur zu Port 443 (und 53, ein Resolver, dessen Antwort für UDP zu lang ist), also nicht zu einer Datenbank dieses Hosts (ein seccomp-Filter lehnt ab, was diese Regel nicht sieht: MPTCP und andere Protokolle, TCP Fast Open, io_uring); hinter einem Proxy auf einem anderen Port kann er nicht senden; ab Linux 6.12 signalisiert er auch keinem anderen Prozess. Er hält keine Datei offen, die sein Starter offen gelassen hat. Vom Server selbst gestartet (der Standard) läuft er unter dem Benutzer des Servers; einen Socket auf der Platte kann er dann noch erreichen (eine Datenbank, die diesem Benutzer vertraut, ein Container-Daemon), und auf einem Kernel ohne Landlock liest er die Dateien dieses Benutzers, auch eine Secret-Datei unter `/etc`. Für `live` auf einer Installation mit mehr als deinen eigenen Mandanten gib ihm einen eigenen Benutzer:

- **Docker**: `COMPOSE_FILE=compose.yaml:deploy/compose.eric.yaml` und `DECUMA_ERIC_LIBRARY` in `.env`. Der Worker ist ein eigener Dienst (Benutzer 10002, read-only, keine Capabilities, nicht im Netz der Datenbank) hinter einem Socket, den nur der Container des Servers teilt, mit höchstens 64 Prozessen.
- **systemd**: eine Unit, die denselben Listener betreibt; nur die Gruppe des Servers erreicht sein Verzeichnis.

  ```ini
  # /etc/systemd/system/decuma-eric.service
  [Service]
  ExecStart=/usr/local/bin/decuma-eric-worker --listen /run/decuma-eric/worker.sock
  Environment=DECUMA_ERIC_HOME=/opt/eric DECUMA_ERIC_MODE=test
  User=decuma-eric
  Group=decuma
  RuntimeDirectory=decuma-eric
  RuntimeDirectoryMode=0750
  PrivateTmp=yes
  ProtectSystem=strict
  ProtectHome=yes
  NoNewPrivileges=yes
  TasksMax=64
  CapabilityBoundingSet=
  RestrictAddressFamilies=AF_UNIX AF_INET AF_INET6 AF_NETLINK
  Restart=on-failure

  [Install]
  WantedBy=multi-user.target
  ```

  und `DECUMA_ERIC_WORKER=unix:/run/decuma-eric/worker.sock` für den Server. Starte ihn vor dem Server und stoppe ihn danach. Der Listener braucht Landlock und startet ohne nicht. Er liest nie eine Anfrage, ist nicht dumpbar und gewinnt keine Rechte; höchstens acht Worker laufen gleichzeitig.

  Was eine feindlich gewordene Bibliothek von dort erreicht: Zertifikat und PIN ihres eigenen Aufrufs, Port 443 jedes Hosts und UDP (Landlock kennt Ports, keine Hosts: Eine Firewall-Regel für Benutzer oder Container des Workers nennt `datenannahme.elster.de`, wo du das willst). Nicht die eines anderen Mandanten: Die anderen Worker und der Listener haben denselben Benutzer, aber ein eingeschränkter Prozess kann sie weder verfolgen noch ihren Speicher lesen, einen Socket an die Stelle des Dienstes setzen oder eine Datei schreiben. Vor Linux 6.12 kann er sie signalisieren (beenden): Übermittlungen dieses Moments sind unbekannt, nichts wird eingesammelt. Nicht abgedeckt: ein Fehler des Kernels, und was die Bibliothek über ihre eigene Verbindung sendet.
- **Dein eigener Wrapper** (`DECUMA_ERIC_WORKER=/path/to/script`): Er bekommt `DECUMA_ERIC_HOME` und `DECUMA_ERIC_MODE` in einer sonst leeren Umgebung (kein `PATH`), muss beide weitergeben, Standardein- und -ausgabe unverändert durchreichen und einen Worker pro Aufruf starten. Ein Container: `exec /usr/bin/docker run --rm -i --user 10002 --read-only --tmpfs /tmp -v /opt/eric:/opt/eric:ro -e DECUMA_ERIC_HOME=/opt/eric -e DECUMA_ERIC_MODE="$DECUMA_ERIC_MODE" --entrypoint decuma-eric-worker decuma:local` (die Rechte des Daemons sind die des Wrappers: nur dort, wo niemand sonst ihn starten darf).

Kein Kill des Servers erreicht einen Worker eines anderen Benutzers oder in einem Container. Der Worker beendet sich deshalb nach 140 Sekunden selbst und lehnt das Senden ab, wenn er mehr als 90 Sekunden nach der Anfrage gestartet wurde, und niemand kann den Ausgang einer Übermittlung erfassen, bevor zehn Minuten vergangen sind. Unter einem anderen Benutzer protokolliert er in ein neues privates Verzeichnis seines temporären Verzeichnisses und entfernt es; nimm ein privates `/tmp` (wie oben), damit nichts zurückbleibt, wenn er beendet wird. Unter dem Benutzer des Servers ist das Verzeichnis das des Servers (`TMPDIR`; ein tmpfs ist am besten); was ein beendeter Server in `decuma-eric-<uid>` zurücklässt, wird beim nächsten Start entfernt. Mit dem Flag ist der Serverprozess nicht dumpbar (kein Core Dump, kein Debugger desselben Benutzers).

### Das Journal, Wiederherstellung und Kopien

Eine aus einem Backup wiederhergestellte Datenbank weiß nicht, was danach gesendet wurde, und eine Kopie davon würde dieselbe Meldung noch einmal senden. Das Journal weiß es: eine Datei vor einer Live-Übermittlung, eine mit ihrer Antwort, unter `DECUMA_ERIC_JOURNAL`. Es enthält Name und Zeitraum der Meldung, die IDs und Hashes ihrer Freigabe und ihres Datensatzes, den Ausgang und das Transferticket, keine Werte und kein Zertifikat; pro Mandant ein Verzeichnis, mit einer ID, die auch die Datenbank hat. **Halte es auf dauerhaftem Speicher getrennt von der Datenbank und ihren Backups; stelle es nie zusammen mit der Datenbank wieder her, starte nie ein leeres.** Sichere es fortlaufend, wenn du magst (Dateien kommen nur hinzu).

- Eine Live-Übermittlung, die die Datenbank nicht kennt, sperrt ihren Zeitraum auf jedem Weg, auch von Hand. Eine Person erfasst jede, die älteste zuerst (`filing.attempts` listet sie, `filing.resolve_attempt`): dass sie angekommen ist, mit ihrem Transferticket, oder dass nicht. Wo das Backup die Freigabe enthält, wird die Meldung erfasst, wie sie freigegeben wurde; wo nicht, mit ihren Werten (`filing.record_external`, `zusammenfassende_meldung.record_external`), auch als weitere Version eines bereits gemeldeten Zeitraums. Was ELSTER angenommen hat, lässt sich nicht als nicht angekommen erfassen.
- Ein Journal ohne die ID der Datenbank, oder dem eine Übermittlung fehlt, die die Datenbank als angenommen kennt (ein leeres oder verlorenes Verzeichnis, eine Kopie der Installation auf einem anderen Host), sperrt jede Live-Übermittlung dieses Mandanten. Nur eine Datenbank, die von vor der ersten Live-Übermittlung wiederhergestellt wurde, zusammen mit einem verlorenen Journal, wird nicht erkannt.
- Der Name eines Eintrags sagt, wozu er gehört (`<attempt>.<Meldungsart>.<first day>.<last day>.json`, seine Antwort `<attempt>.result`). Einer, der sich nicht lesen lässt, sperrt diese Meldung und was ihren Zeitraum überschneidet auf jedem Weg, auch von Hand: Er wird nie als fehlend genommen. Erst erfassen, dann die Datei wegräumen: Vergleiche den Zeitraum in Mein ELSTER; was angekommen ist, wird mit seinem Transferticket erfasst, während die Datei noch sperrt (`filing.record_external`, `zusammenfassende_meldung.record_external`). Ein Fall ist umgekehrt: Wo `filing.attempts` den Versuch selbst als unbekannt zeigt (die Datenbank hat keine Antwort) und seine Datei `<attempt>.result` beschädigt ist, lässt sich nichts erfassen, solange diese Datei da ist. Räume nur diese Datei weg, nie den Eintrag (`….json`): Der Versuch bleibt unbekannt und sperrt seinen Zeitraum auf jedem Weg, bis eine Person ihn auflöst (`filing.resolve_attempt`). Eine reparierte Datei ist wieder ein Eintrag. Eine Datei mit anderem Namen wird übergangen. Ein Verzeichnis, das sich nicht lesen lässt, sperrt jeden Weg seines Mandanten. Die Meldung selbst lässt sich immer lesen; sie sagt das.
- Ein Ergebnis, das nicht in die Datenbank geschrieben werden konnte, wird aus dem Journal übernommen, sobald seine eigene Aufgabe es nicht mehr schreibt.
- Ein Mandant wird nicht gelöscht, während eine seiner Übermittlungen läuft (versuch es in ein paar Minuten noch einmal). Die Löschung entfernt sein Verzeichnis, solange das Flag an ist; mit dem Flag aus entferne `$DECUMA_ERIC_JOURNAL/<mandant_id>` selbst. Das Journal ist keine Aufzeichnung der Buchhaltung: Meldung, Transferticket und Protokoll liegen in der Datenbank und im Export, den die Person vor der Löschung ziehen soll; sie danach aufzubewahren ist Pflicht des Mandanten selbst (§ 147 AO). Eine Übermittlung, die nur das Journal kannte (nach einer Wiederherstellung, nicht erfasst), findet sich dann nur noch in Mein ELSTER: Erfasse sie zuerst.

**Wiederherstellung**: Setz zuerst `DECUMA_ERIC_MODE=test`. Mit dem Journal zur Hand braucht es nichts weiter: Die Personen erfassen, was es nennt. Ohne es vergleiche jede Meldung seit dem Backup mit den übermittelten Formularen in Mein ELSTER und erfasse, was fehlt; das ist der eigene Abgleich des Mandanten, deshalb wird er pro Mandant bestätigt: Schreib die Zeit der Wiederherstellung in die Datei `compared` seines Verzeichnisses (`mkdir -p $DECUMA_ERIC_JOURNAL/<mandant_id> && date -u +%FT%TZ > $DECUMA_ERIC_JOURNAL/<mandant_id>/compared`, als Benutzer des Servers). Sie gilt für das, was die Datenbank von vor dieser Zeit kennt, und für nichts Späteres als die Datei selbst; sie verdeckt keinen Eintrag eines Journals, und eine Zeit in der Zukunft wird abgelehnt. Dann `live` setzen. Eine Kopie für Tests bekommt nie `live`.

**`DECUMA_SECRET_KEY` wechseln**: Gespeicherte Geheimnisse öffnen sich nur mit dem Schlüssel, mit dem sie gespeichert wurden. Entferne die Zertifikate (`elster.certificate_remove`), setz den neuen Schlüssel, starte neu, speichere sie wieder; Webhooks brauchen ebenfalls neue Secrets. Ein abgeflossenes Zertifikat wird in Mein ELSTER widerrufen, nicht hier. Ein Datenbank-Backup enthält Zertifikate verschlüsselt: Bewahre den Schlüssel getrennt davon auf.

## TLS

Jeder Reverse Proxy funktioniert. Zum Beispiel Caddy, das Zertifikate selbst holt:

```
decuma.example.com {
	reverse_proxy 127.0.0.1:8080
}
```

Der Server nimmt die Adresse des Aufrufers (für die Limits bei Anmeldung und Registrierung) aus `X-Forwarded-For` nur, wenn die Anfrage von dieser Maschine kommt (Loopback) oder von einem Proxy, der in `DECUMA_TRUSTED_PROXIES` steht (kommagetrennte Adressen oder CIDRs), und dann nur den letzten Eintrag, den dieser Proxy angefügt hat. Mehrere `X-Forwarded-For`-Zeilen gelten als eine Liste in ihrer Reihenfolge. Unter Docker erreicht der Proxy auf dem Host den Container vom Gateway des Docker-Netzes aus: `DECUMA_TRUSTED_PROXIES` muss es nennen, sonst zählt jeder Aufrufer als diese eine Adresse, und die fehlgeschlagenen Anmeldungen eines Aufrufers bremsen alle. Für den Zugang `domain` ergänzt `deploy/setup.sh` `deploy/compose.domain.yaml`, das dem Netz das feste Subnetz `172.30.80.0/24` gibt (`DECUMA_SUBNET`, `DECUMA_GATEWAY` ändern es, zum Beispiel für eine zweite Installation auf derselben Maschine), und setzt `DECUMA_TRUSTED_PROXIES` nur auf sein Gateway `172.30.80.1`; lass `DECUMA_BIND` dann auf 127.0.0.1, sonst könnten Aufrufer aus dem Netz sich selbst benennen. Eine vorher eingerichtete Installation braucht einmal `docker compose down`, damit das Netz neu angelegt wird. Bei einem anderen Aufbau setz `DECUMA_TRUSTED_PROXIES` auf die Adresse, von der dein Proxy sich verbindet. Eine Quelle ist eine IPv4-Adresse oder ein IPv6-/64.

Eine Bank, die von einem Bankzugang zurückkehrt, öffnet `/bank/callback?state=...&code=...`. Die App entfernt die Query sofort aus der Adresse und sendet keinen Referer, aber das Access-Log des Proxys behält die Anfragezeile: Der State ist nur einmal gültig und läuft nach 30 Minuten ab, der Code ist ohne den Anbieter-Schlüssel der Installation nutzlos; lass die Query aus dem Log weg oder halte das Log so privat wie die Datenbank.
