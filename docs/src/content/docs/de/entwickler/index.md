---
title: Entwickler
description: "Auf OpenDecuma aufbauen: ein Command-Layer hinter REST API, CLI, MCP-Server und SDKs, mit Dry Run, Freigaberichtlinie, Events und Ports für eigene Anbieter."
---

Jede Fähigkeit von OpenDecuma ist ein Command (eine Änderung) oder eine Query (ein Lesen) in einer Registry. Die Web-App nutzt sie über die REST API; das können deine Skripte, Integrationen und Agents auch. Nichts geht nur in der Oberfläche, und nichts geht nur über die API.

| Oberfläche | Für | Seite |
|---|---|---|
| REST API | Jede Sprache über HTTP; OpenAPI 3.1 unter `/v1/openapi.json` | [REST](/docs/entwickler/rest), [API-Referenz](/docs/referenz/api) |
| CLI | Shell-Skripte und Menschen am Terminal; ein Unterbefehl pro Command und Query | [CLI](/docs/entwickler/cli), [CLI-Befehle](/docs/referenz/cli) |
| MCP | KI-Apps und Agents, über stdio oder Streamable HTTP | [MCP](/docs/entwickler/mcp), [MCP-Tools](/docs/referenz/mcp) |
| SDKs | Python, TypeScript, Rust: typisierte Commands, Fehler, Listen, Events, der Agent-Loop | [SDKs](/docs/entwickler/sdks) |

Auf jeder Oberfläche laufen dieselben Prüfungen: Payload, Rechte, Freigabeklasse und Freigaberichtlinie, zweiter Faktor. Ein Command kann als Dry Run laufen (Prüfungen und Handler, dann zurückgerollt), trägt eine `rationale`, die im Command-Log gespeichert wird, und antwortet mit Warnungen und einem nächsten Schritt, nach dem ein Agent handeln kann. Events gehen über Webhooks, `event.poll` oder Consumer deines eigenen Builds hinaus.

OpenDecuma liefert keinen Modellanbieter, keine Prompts und keinen Agent. Es liefert die Ports, um deine eigenen anzuschließen (Belege lesen, Entscheidungen, eine Bankverbindung, eine Agent-Runtime), mit typisierten Anfragen und Ergebnissen und Test-Fakes: [Ports und Hooks](/docs/entwickler/ports-hooks).

Zum Ausprobieren: Eine [Demo-Instanz](/docs/start/demo) mit der synthetischen Muster GmbH gibt einen API-Schlüssel und einen ersten Aufruf aus. Wie es gebaut ist: [Architektur](/docs/entwickler/architektur). Wie Ergebnisse geprüft werden: [Verifikation](/docs/entwickler/verifikation). Quellcode: [github.com/rapha-red/open-decuma](https://github.com/rapha-red/open-decuma).
