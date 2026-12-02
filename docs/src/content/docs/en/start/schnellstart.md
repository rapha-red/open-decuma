---
title: Quickstart
description: "Install OpenDecuma on your own machine with Docker Compose: one setup script, four questions, and a one-time link for the first account."
---

You need a Linux machine (or macOS, or Windows with WSL 2) with Docker and Compose 2.23 or later, `curl`, 3 GB of memory and 6 GB of free disk for the first build.

```sh
git clone https://github.com/rapha-red/open-decuma decuma && cd decuma
sh deploy/setup.sh
```

1. The setup checks the machine and changes nothing until every check passes; each problem is one line saying what to fix.
2. It asks four questions (way in, Zeitzone, Belegablage, SMTP; Enter takes the default) and writes `.env`.
3. It builds the image (the first build compiles from source and takes 10 to 30 minutes), starts PostgreSQL and the server, and prints a one-time link.
4. Open the link: it creates the first account and continues with your first Mandant.

A new link, when the first one has expired (it works 10 minutes and once):

```sh
docker compose exec decuma decuma setup-link
```

Keep `.env` with your backups: the database cannot be opened without its passwords.

## Next

- Use beyond this machine, SMTP, Belege by e-mail, configuration and TLS: [Self-hosting](/en/docs/self-hosting).
- Backups before you enter real data: [Backup](/en/docs/self-hosting/backup).
- Your first Belege and Buchungen: [Belege](/en/docs/guides/belege).
- An API-Schlüssel for a script or an agent: [REST API](/en/docs/developers/rest).
