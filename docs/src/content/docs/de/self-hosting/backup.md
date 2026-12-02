---
title: Backup
description: Eine OpenDecuma-Installation sichern, die Datenbank und die Belegablage zur selben Zeit, und wie du sie wiederherstellst.
---

Der Zustand ist die Datenbank und die Belegablage; sichere beide, zur selben Zeit, und bewahre sie so lange auf, wie die Aufbewahrungsfristen der Bücher es verlangen.

Die Archive enthalten die Bücher; halte sie nur für dich lesbar (`umask 077`), zusammen mit `.env`.

```sh
umask 077
docker compose exec -T db pg_dump -U postgres -Fc decuma > decuma-$(date +%F).dump
docker compose exec -T decuma tar -czf - -C /var/lib/decuma/ablage . > ablage-$(date +%F).tgz   # oder den eingebundenen Ordner kopieren
```

Wiederherstellen in eine neue Installation, deren Rollen und leere Datenbank existieren: `pg_restore -U postgres -d decuma decuma-....dump` (die Eigentümer behalten: Die Löschfunktion muss `decuma_deletion` gehören), das Archiv in die Ablage entpacken (`tar -xzf - -C /var/lib/decuma/ablage`), dann `migrate` und `serve`. Wo `DECUMA_ERIC_MODE=live` gesetzt war, lies zuerst [Das Journal, Wiederherstellung und Kopien](/docs/self-hosting#das-journal-wiederherstellung-und-kopien): Das Journal wird nicht mit der Datenbank wiederhergestellt. Belege werden nach ihrem Eingang nie geändert, deshalb lässt sich die Ablage auch inkrementell kopieren (`rsync`). Teste eine Wiederherstellung, bevor du dich darauf verlässt.
