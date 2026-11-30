#!/usr/bin/env python3
"""One month of an agent's work for a synthetic GmbH, over MCP only (proof of UI/API parity).

Starts `decuma dev` (its own throwaway database, the reading fake, a clock moved through January 2026),
lets a person do what only a person does (register, create the Mandant, the second factor, the
API-Schlüssel, the Freigaberichtlinie), then works January 2026 as an agent through the MCP
endpoint with that key: master data, Bankkonto and statement import, Beleg upload with reading,
Vorschlag and booking, a Rückfrage answered, an invoice issued, its payment matched, the
Voranmeldung prepared up to the human Freigabe (refused to the agent by design), Fristen and a
report read. The agent finds its next step in attention.list (what needs attention, most urgent
first) and calls the Command the item names; the month ends with the Freigabe as the only open
step. Prints one line per step with the Command it used, then "agent month: ok".

    scripts/agent-month.py [path to the decuma binary, default target/debug/decuma]

Needs DECUMA_DEV_POSTGRES_URL (as `decuma dev`). Synthetic data only; standard library only.
"""

import base64
import hashlib
import hmac
import json
import os
import struct
import subprocess
import sys
import time
import urllib.error
import urllib.request

BIN = sys.argv[1] if len(sys.argv) > 1 else "target/debug/decuma"
STEPS = []


def http(url, body=None, headers=None, method="POST"):
    data = None if body is None else (body if isinstance(body, bytes) else json.dumps(body).encode())
    req = urllib.request.Request(url, data=data, method=method, headers={"Content-Type": "application/json", **(headers or {})})
    try:
        with urllib.request.urlopen(req, timeout=60) as r:
            text = r.read().decode()
            return r.status, json.loads(text) if text else None
    except urllib.error.HTTPError as e:
        text = e.read().decode()
        return e.code, json.loads(text) if text else None


def totp(secret_b32, t=None):
    key = base64.b32decode(secret_b32.upper() + "=" * (-len(secret_b32) % 8))
    mac = hmac.new(key, struct.pack(">Q", int((t or time.time()) // 30)), hashlib.sha1).digest()
    o = mac[-1] & 15
    return f"{(struct.unpack('>I', mac[o:o + 4])[0] & 0x7FFFFFFF) % 1_000_000:06d}"


class Person:
    """A person over REST with a session: only what is a person's by design."""

    def __init__(self, url):
        self.url, self.token, self.mandant = url, None, None

    def __call__(self, kind, name, payload):
        h = {"X-Decuma-Client": "script"}
        if self.token:
            h["Authorization"] = f"Bearer {self.token}"
        if self.mandant:
            h["Decuma-Mandant"] = self.mandant
        s, r = http(f"{self.url}/v1/{kind}/{name}", {"payload": payload}, h)
        assert s == 200, f"person {name}: {s} {r}"
        STEPS.append(("person (REST, by design)", name, "ok"))
        return r


class Agent:
    """The agent: every call is an MCP tool call to /mcp with the API-Schlüssel."""

    def __init__(self, url, key):
        self.url, self.key, self.n = url, key, 0

    def rpc(self, method, params=None):
        self.n += 1
        s, r = http(
            f"{self.url}/mcp",
            {"jsonrpc": "2.0", "id": self.n, "method": method, "params": params or {}},
            {"Authorization": f"Bearer {self.key}", "Accept": "application/json, text/event-stream", "MCP-Protocol-Version": "2025-06-18"},
        )
        assert s == 200 and "result" in r, f"{method}: {s} {r}"
        return r["result"]

    def tool(self, name, payload, why=None, step=None, expect_error=None):
        args = {"payload": payload}
        if why:
            args["rationale"] = why
        r = self.rpc("tools/call", {"name": name.replace(".", "_"), "arguments": args})
        out = r["structuredContent"]
        if expect_error:
            assert r["isError"] and out["code"] == expect_error, f"{name}: expected {expect_error}, got {out}"
            STEPS.append((step or name, name, f"refused {expect_error} (by design)"))
            return out
        assert not r["isError"], f"{name}: {out}"
        STEPS.append((step or name, name, "ok"))
        return out["result"]


def clock(url, at):
    """The month passes: the harness moves the clock of decuma dev (no agent call)."""
    assert http(f"{url}/dev/clock", {"time": at}, method="PUT")[0] == 200


def pdf(text):
    return f"%PDF-1.4\n% {text} (synthetic)\n%%EOF\n".encode()


def run(url):
    person = Person(url)
    # --- The person: what only a person does (ADR 0036, 0046, 0047). ---
    person("commands", "account.register", {"email": "inhaberin@example.com", "password": "beispiel-passwort-2026", "display_name": "Ina Beispiel"})  # leakguard: allow (synthetic)
    _, post = http(f"{url}/dev/post", method="GET")  # the mail sink of decuma dev
    link = [p["link"] for p in post if p["an"] == "inhaberin@example.com"][-1]  # leakguard: allow (synthetic)
    person("commands", "account.confirm_email", {"token": link.split("token=")[1].split("&")[0]})
    person.token = person("commands", "session.sign_in", {"email": "inhaberin@example.com", "password": "beispiel-passwort-2026"})["token"]  # leakguard: allow (synthetic)
    person.mandant = person("commands", "mandant.create", {"display_name": "Beispiel Werkstatt GmbH", "mandantenart": "juristische_person", "rechtsform": "gmbh"})["mandant_id"]
    secret = person("commands", "account.second_factor.set_up", {"password": "beispiel-passwort-2026"})["secret"]  # leakguard: allow (synthetic)
    person("commands", "account.second_factor.confirm", {"code": totp(secret)})
    key = person("commands", "api_key.create", {"name": "Agent Buchhaltung", "approval_classes": ["ledger_write", "external_communication", "filing", "administration"]})["token"]
    for klasse in ["ledger_write", "external_communication"]:
        person("commands", "approval_policy.set_cell", {"approval_class": klasse, "column": "api_schluessel", "entscheidung": "darf_allein"})

    # --- The agent, over MCP only. ---
    agent = Agent(url, key)

    def todo(kind):
        """The agent's next step: the first item of attention.list of this kind, its Command called."""
        items = agent.tool("attention.list", {}, step="attention")["items"]
        item = next((i for i in items if i["kind"] == kind), None)
        assert item, f"no {kind} in {[(i['kind'], i['reference']) for i in items]}"
        return agent.tool(item["next_command"], item["next_payload"] or {}, f"Nächster Schritt laut attention.list: {item['text']}", f"attention: {kind}")

    tools = {t["title"] for t in agent.rpc("tools/list")["tools"]}
    assert "filing.release" not in tools and "category.list" in tools, sorted(tools)
    STEPS.append(("tool list", "tools/list", f"{len(tools)} tools; filing.release not among them"))

    # Onboarding data.
    agent.tool("master_data.set", {"finanzamt": "Finanzamt Beispielstadt", "registergericht": "Amtsgericht Beispielstadt", "registernummer": "HRB 0001", "steuernummer": "Beispiel-Steuernummer"}, "Stammdaten laut Gesellschaftsvertrag", "onboarding")
    agent.tool("master_data.set_from", {"valid_from": "2026-01-01", "besteuerungsart": "soll", "voranmeldungszeitraum": "monat", "kleinunternehmer": False, "wirtschaftsjahr_beginn_monat": 1, "finanzamt_land": "NW"}, "Besteuerung ab Gründung", "onboarding")
    agent.tool("mandant.readiness", {}, step="onboarding check")

    # Bankkonto and the January statement (a CSV with the agent's own mapping profile).
    bank = agent.tool("bank_account.create", {"name": "Geschäftskonto", "iban": "DE00000000000000000002", "opening_balance": "0.00", "opened_on": "2026-01-01"}, "Bankkonto laut Kontoauszug", "bank account")["bank_account_id"]  # leakguard: allow (synthetic)

    # A Beleg: upload, the reading port (fake) reads it, the Vorschlag, the booking.
    def beleg(text, felder, why):
        bytes_ = pdf(text)
        h = agent.tool("file.store", {"media_type": "application/pdf", "content": base64.b64encode(bytes_).decode()}, why, "Beleg upload")["hash"]
        # The harness plays the reading provider (DECUMA_READING=fake); no agent call.
        s, _ = http(f"{url}/dev/lesung/{h}", {"felder": felder}, method="PUT")
        assert s == 200
        return agent.tool("beleg.deliver", {"pages": [h], "channel": "api"}, why, "Beleg reading")

    g = lambda v: {"wert": v, "zustand": "gelesen"}  # noqa: E731
    gelesen = {
        "belegart": g("rechnung"), "aussteller": g("Beispiel Bürobedarf GmbH"), "belegdatum": g("2026-01-07"),
        "leistungsdatum": g("2026-01-07"), "rechnungsnummer": g("BB-2026-07"), "brutto": g("119.00"),
        "zeilen": [{"kategorie": g("buerobedarf"), "netto": g("100.00"), "steuersatz": g("19")}],
    }
    b = beleg("Bürobedarf Januar", gelesen, "Eingangsrechnung Bürobedarf eingeliefert")
    offen = todo("beleg")  # inbox.list with the open states
    assert [z["case_id"] for z in offen["rows"]] == [b["case_id"]], offen
    v = agent.tool("case.get", {"case_id": b["case_id"]}, step="Vorschlag read")
    assert v["proposal"], v
    kat = agent.tool("category.list", {"date": "2026-01-07", "direction": "ausgabe"}, step="Kategorie check")
    assert any(k["schluessel"] == "buerobedarf" for k in kat["entries"]), kat
    erfasst = agent.tool("buchung.record", {
        "beleg_id": b["beleg_id"], "case_id": b["case_id"], "paid": "noch_offen",
        "belegdaten": {"belegart": "rechnung", "issuer": "Beispiel Bürobedarf GmbH", "belegdatum": "2026-01-07", "leistungsdatum": "2026-01-07",
                       "rechnungsnummer": "BB-2026-07", "brutto": "119.00", "rows": [{"category": "buerobedarf", "netto": "100.00", "steuersatz": "19"}]},
    }, "Vorschlag geprüft und gebucht", "booking")
    assert erfasst["buchung_id"], erfasst

    # The same Beleg once more as another file: the instance asks "Ist das derselbe Beleg?".
    b2 = beleg("Bürobedarf Januar, Scan", gelesen, "Zweiter Scan derselben Rechnung eingeliefert")
    fragen = todo("question")  # inbox.list of the Vorgänge with a Rückfrage
    assert [z["case_id"] for z in fragen["rows"]] == [b2["case_id"]], fragen
    r = agent.tool("case.get", {"case_id": b2["case_id"]}, step="Rückfrage read")["questions"][0]
    a = agent.tool("question.answer", {"question_id": r["question_id"], "answer": "derselbe"}, "Zweiter Scan derselben Rechnung", "Rückfrage answered")
    assert a["state"] == "erledigt_ohne_buchung", a

    # An invoice to a customer, issued.
    clock(url, "2026-01-12T09:00:00Z")
    agent.tool("invoice_details.set", {"sender": {"street": "Beispielstraße 1", "postal_code": "12345", "city": "Beispielstadt"}, "zahlungsziel_tage": 14}, "Rechnungsangaben der Gesellschaft", "invoice setup")
    agent.tool("invoice_details.set_sender_identity", {"email": "rechnung@example.com", "ust_idnr": "DE000000003"}, "Absenderangaben der Gesellschaft", "invoice setup")  # leakguard: allow (synthetic)
    kunde = agent.tool("business_partner.create", {"roles": ["kunde"], "name": "Muster Kunde AG", "number": "K-001", "street": "Kundenweg 2", "postal_code": "54321", "city": "Kundenstadt", "customer_kind": "unternehmer", "email_invoice": "buchhaltung@example.com"}, "Neuer Kunde", "invoice setup")["business_partner_id"]  # leakguard: allow (synthetic)
    entwurf = agent.tool("invoice.create_draft", {"customer_id": kunde, "leistungsdatum": "2026-01-12", "line_items": [{"name": "Reparatur", "quantity": "10", "unit": "Stunde", "net_price": "100.00", "category": "erloes_inland_19", "steuersatz": "19"}]}, "Reparaturauftrag abgerechnet", "invoice")["invoice_id"]
    ausgestellt = agent.tool("invoice.issue", {"invoice_id": entwurf, "invoice_date": "2026-01-12"}, "Rechnung ausgestellt", "invoice issued")
    nummer = ausgestellt["number"]

    # The January statement: the customer pays the invoice, the Bürobedarf is paid.
    clock(url, "2026-02-02T09:00:00Z")
    profil = agent.tool("bank_profile.create", {"name": "Hausbank CSV", "profile": {
        "trennzeichen": ";", "encoding": "utf-8", "kopfzeilen": 1, "fusszeilen": 0,
        "ueberschriften": ["Buchungstag", "Name", "Verwendungszweck", "Betrag", "Saldo", "Bankreferenz"], "datumsformat": "TT.MM.JJJJ",
        "dezimaltrenner": ",", "tausendertrenner": ".",
        "columns": {"posting_date": 1, "name": 2, "remittance_info": 3, "amount": 4, "saldo": 5, "bank_reference": 6},
        "vorzeichen": {"kind": "im_betrag"}}}, "Profil für den CSV-Export der Hausbank", "bank import")["profile_id"]
    csv = ("Buchungstag;Name;Verwendungszweck;Betrag;Saldo;Bankreferenz\n"
           f"20.01.2026;Muster Kunde AG;{nummer};1.190,00;1.190,00;REF-1\n"
           "22.01.2026;Beispiel Bürobedarf GmbH;BB-2026-07;-119,00;1.071,00;REF-2\n")
    imp = agent.tool("bank_file.import", {"bank_account_id": bank, "profile_id": profil, "content": base64.b64encode(csv.encode()).decode()}, "Kontoauszug Januar", "bank import")
    assert imp["rows_new"] == 2, imp
    z = todo("bank_transaction")  # both fit exactly one candidate: bank_transaction.assign_matching
    assert z["count"] == 2, z

    # The Journal is the witness: the Bürobedarf, the invoice and the two payments, nothing twice.
    j = agent.tool("journal.list", {"von": "2026-01-01", "bis": "2026-01-31"}, step="journal read")
    assert j["total"] == 4, j

    # The Voranmeldung of January asks one fact first: the agent records the person's answer to what attention.list names.
    items = agent.tool("attention.list", {}, step="attention")["items"]
    assert (items[0]["reference"], items[0]["next_command"]) == ("ustva-2026-01", "organkreis.answer"), items[0]
    agent.tool(items[0]["next_command"], {"answer": "nein"}, "Die Gesellschaft gehört keinem Organkreis an", "attention: filing")

    # Nothing is open but the Freigabe of January, which is a person's (attention.list says why).
    items = agent.tool("attention.list", {}, step="attention")["items"]
    offen = [(i["kind"], i["reference"], i["next_command"]) for i in items if i["kind"] != "notice"]
    assert offen == [("release", "ustva-2026-01", "filing.release")], items
    assert items[0]["needs_person"] and items[0]["due_on"] == "2026-02-10", items[0]
    STEPS.append(("only open step", "attention.list", "release of ustva-2026-01, needs a person"))

    # The Voranmeldung of January: prepared, the Freigabe is the person's.
    m = agent.tool("filing.get", {"meldung": "ustva-2026-01"}, step="Voranmeldung prepared")
    agent.tool("filing.release", {"meldung": "ustva-2026-01", "hash": m["stand_hash"], "werte": m["stand"]["werte"], "checked": True}, "Freigabe", "Voranmeldung Freigabe", expect_error="needs_human")
    agent.tool("frist.list", {"year": 2026}, step="Fristen read")
    bwa = agent.tool("report.bwa", {"von": "2026-01-01", "bis": "2026-01-31"}, step="report read")
    assert bwa, bwa


def main():
    env = {**os.environ, "DECUMA_READING": "fake"}
    env.pop("DECUMA_MCP", None)  # decuma dev serves /mcp for an API-Schlüssel by default
    proc = subprocess.Popen([BIN, "dev", "--clock", "2026-01-08T09:00:00Z"], stdout=subprocess.PIPE, text=True, env=env)
    try:
        url = None
        for line in proc.stdout:
            if line.startswith("address "):
                url = line.split()[1]
                break
        assert url, "decuma dev printed no address"
        run(url)
    finally:
        proc.terminate()
        proc.wait(timeout=30)
    for step, command, result in STEPS:
        print(f"{step:28} {command:40} {result}")
    print("agent month: ok")


if __name__ == "__main__":
    main()
