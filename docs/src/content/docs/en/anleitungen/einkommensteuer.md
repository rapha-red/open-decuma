---
title: Einkommensteuer
description: "Ask a person only what applies to their Einkommensteuererklärung: from their situation, the query tax_return.questions names the next question, the Anlagen, documents and Werbungskosten items, each with its source."
---

An Einkommensteuererklärung has many sections, and most of them do not apply to a given person. `tax_return.questions` answers the question every client (an interview screen, a conversation, a script) has to settle first: what to ask this person, and in which order. It is deterministic: the same situation always gives the same plan, from rules in the open rule data and knowledge base, with no model involved.

## The situation

A situation is a typed record with 15 Merkmale: household, income sources per person, workplace and job group per job, education, Homeoffice, second household, children, supported persons, health, housing, capital, letting, provision, abroad and events of the year. It may be partial:

- a field left out or `null` is not settled yet;
- an empty list (`"children": []`) is a settled "no";
- a list with entries is a settled "yes".

Store it with `input.set` (kind `situation`, no `bezug`; one per year, a new one replaces the stored one), or pass it straight to the query without storing.

```sh
decuma tax_return.questions --payload '{"year": 2025, "situation": {
  "household": { "status": "single" },
  "persons": [{ "income": [{ "kind": "employee", "workplace": "none", "job_group": "construction_site" }] }]
}}'
```

## The plan

| Field | Holds |
|---|---|
| `next` | The Merkmal to settle next, or none when every Merkmal is settled. Ask it, write the answer into the situation, ask again. |
| `merkmale` | Merkmal 1 to 14 with `applies`, `not_applicable` or `open`. |
| `forms` | Anlagen and their lines that apply, per person. |
| `questions`, `documents` | What to ask and which documents to request. |
| `werbungskosten` | The Werbungskosten items of the person's job group, travel items first for work on changing sites. |
| `facts` | What the rules decide from the situation (for example `first_place`, `collection_point`, `mandatory_assessment`). |
| `open` | Points the situation leaves open: a question back to the person, or a topic Decuma does not compute yet, with the next step. |
| `sections_not_applicable` | Interview sections the situation rules out. |

Every item carries `code`, a `label` in the wording of the form, `person` (index in `persons`), `merkmal`, `source` (the knowledge-base document) and `section` (its heading).

## The loop

1. Call `tax_return.questions` with what you know.
2. Ask `next`. Write the answer into the situation.
3. Repeat until `next` is empty; then ask the `questions` and request the `documents`.

A person on changing building sites is asked about travel and Verpflegungsmehraufwand; an office worker with a fixed workplace about Homeoffice and Arbeitsmittel.

## In the app

The interview "Angaben prüfen" stores the situation from the step Personen. Sections the situation rules out leave the step bar while they hold no Angaben (`tax_return.get`, field `hidden_sections`); they stay listed below the bar and open with one click.

Over REST the query is `POST /v1/queries/tax_return.questions`, over MCP the tool of the same name; the SDKs have it as a generated method. Payload and result: [API reference](/en/docs/reference/api).
