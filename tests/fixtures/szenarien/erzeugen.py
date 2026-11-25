#!/usr/bin/env python3
"""Writes the scenario seeds of this folder (synthetic, written fresh): python3 erzeugen.py tests/fixtures/szenarien"""
import base64, json, sys
from decimal import Decimal as D

OUT = sys.argv[1]


class Seed:
    def __init__(self, zeit, beschreibung, abdeckung):
        self.d = {"beschreibung": beschreibung, "abdeckung": abdeckung, "als": "account", "auf": "mandant",
                  "zeit": zeit, "schritte": []}
        self.n = 0

    def s(self, command, payload, zeit=None, merke=None, erwartet=None, abfrage=False, abgelehnt=False,
          begruendung=None, als="account", auf="mandant", **extra):
        x = {}
        if als:
            x["als"] = als
        if auf:
            x["auf"] = auf
        x["command"] = command
        x["payload"] = payload
        if zeit:
            x["zeit"] = zeit if "T" in zeit else zeit + "T09:00:00Z"
        if merke:
            x["merke"] = merke
        if erwartet:
            x["erwartet"] = erwartet
        if abfrage:
            x["abfrage"] = True
        if abgelehnt:
            x["abgelehnt"] = True
        if begruendung:
            x["begruendung"] = begruendung
        x.update(extra)
        self.d["schritte"].append(x)
        return x

    def beleg(self, text, zeit=None):
        self.n += 1
        h, b = f"h{self.n}", f"b{self.n}"
        pdf = f"%PDF-1.4\n% Synthetischer Beleg: {text}\n%%EOF\n".encode()
        self.s("datei.ablegen", {"medientyp": "application/pdf", "inhalt": base64.b64encode(pdf).decode()},
               zeit=zeit, merke={h: "hash"})
        self.s("beleg.einliefern", {"seiten": [f"${h}"], "kanal": "app"}, merke={b: "beleg_id", f"v{self.n}": "vorgang_id"})
        return f"${b}"

    def eingang(self, datum, aussteller, nr, zeilen, bezahlt="bank", merke=None, hinweis=None, **beleg):
        b = self.beleg(f"{aussteller} {nr}", zeit=datum)
        bd = {"belegart": "rechnung", "aussteller": aussteller, "belegdatum": datum, "leistungsdatum": datum,
              "rechnungsnummer": nr, "rechnung_erhalten_am": datum, "zeilen": zeilen}
        bd.update(beleg)
        return self.s("buchung.erfassen", {"beleg_id": b, "belegdaten": bd, "bezahlt": bezahlt}, merke=merke,
                      **({"hinweis": hinweis} if hinweis else {}))

    def belegdaten(self, b, datum, aussteller, nr):
        """Belegdaten of a Beleg booked by hand (they date its Vorsteuer)."""
        self.s("belegdaten.korrigieren", {"beleg_id": b, "belegdaten": {
            "belegart": "rechnung", "aussteller": aussteller, "belegdatum": datum, "leistungsdatum": datum,
            "rechnungsnummer": nr, "rechnung_erhalten_am": datum, "zeilen": []}})

    def zahlen(self, schluessel, datum, jahr=None, bank="$bank"):
        """The payment of a tax on its day, as one Buchung (steuerzahlung.vermerken)."""
        p = {"jahr": jahr or int(datum[:4]), "schluessel": schluessel, "gezahlt_am": datum}
        if bank:
            p["bankkonto_id"] = bank
        self.s("steuerzahlung.vermerken", p, zeit=datum + "T12:00:00Z")

    def melden(self, kennung, zeit, art="meldung"):
        v = kennung.replace("-", "_")
        self.s(f"{art}.lesen", {"meldung": f"ustva-{kennung}"} if art == "meldung" else {"meldung": kennung},
               zeit=zeit, abfrage=True, merke={f"{v}_hash": "stand_hash", f"{v}_werte": "stand.werte"})
        m = f"ustva-{kennung}" if art == "meldung" else kennung
        self.s(f"{art}.freigeben", {"meldung": m, "hash": f"${v}_hash", "werte": f"${v}_werte", "geprueft": True})
        self.s(f"{art}.uebermitteln", {"meldung": m, "weg": "von_hand"})
        self.s(f"{art}.als_uebermittelt_vermerken", {"meldung": m, "transferticket": f"et-{m}"})

    def schreiben(self, name):
        # One step per line, so that the leakguard marker of a step stays on its line.
        kopf = {k: v for k, v in self.d.items() if k != "schritte"}
        text = json.dumps(kopf, ensure_ascii=False, indent=1)[:-2] + ',\n "schritte": [\n'
        text += ",\n".join("  " + json.dumps(x, ensure_ascii=False) for x in self.d["schritte"])
        with open(f"{OUT}/{name}.json", "w") as f:
            f.write(text + "\n ]\n}\n")


def eigen(zweck):
    return {"begruendung": "Synthetischer Beleg des Szenarios", "empfaenger": "-", "zweck": zweck}


def zeilen(*z):
    return [{"konto": k, "seite": "soll" if s == "s" else "haben", "betrag": b} for k, s, b in z]


# ---------------------------------------------------------------- (a) GmbH 2026 -> 2027
def gmbh():
    g = Seed("2026-01-02T09:00:00Z",
             "Beispiel Lichttechnik GmbH (synthetic): an established GmbH opening 2026 with the values of a "
             "year closed elsewhere; Soll, monthly Voranmeldungen with Dauerfristverlängerung and "
             "Sondervorauszahlung; domestic and EU customers (Zusammenfassende Meldung), a supplier in USD "
             "and one in the EU (reverse charge), Skonto, a Forderungsausfall, rent as Fixkosten, two "
             "employees, a machine with AfA and a GWG; the year-end with provisions and taxes, Feststellung, "
             "Ausschüttung with Kapitalertragsteuer, the lock with its Saldenvortrag, and the first quarter "
             "of 2027. All names and amounts invented.",
             ["Dauerfristverlängerung + Sondervorauszahlung across twelve filed months: Fristen and Kz 39",
              "§ 17 corrections (Skonto, Forderungsausfall) landing in a later month than a filed invoice",
              "payroll, AfA and Fixkosten feeding one Jahresabschluss with its taxes",
              "Feststellung -> Ausschüttung -> festschreiben -> Saldenvortrag -> 2027 bookings and payroll",
              "every report balance across the year change"])
    s = g.s
    s("account.registrieren", {"email": "inhaberin.licht@example.com", "passwort": "szenario-passwort-2026",
                               "anzeigename": "Ina Beispiel"}, als=None, auf=None, merke={"account": "account_id"})
    s("account.email_bestaetigt_markieren", {}, als="system", auf=None, konto="account")
    s("mandant.anlegen", {"anzeigename": "Beispiel Lichttechnik GmbH", "mandantenart": "juristische_person",
                          "rechtsform": "gmbh"}, auf=None, merke={"mandant": "mandant_id"})
    s("stammdaten.setzen", {"finanzamt": "Finanzamt Beispielstadt", "registergericht": "Amtsgericht Beispielstadt",
                            "registernummer": "HRB 0000", "steuernummer": "Beispiel-Steuernummer"})
    s("stammdaten.ab_setzen", {"gueltig_ab": "2026-01-01", "besteuerungsart": "soll", "voranmeldungszeitraum": "monat",
                               "kleinunternehmer": False, "wirtschaftsjahr_beginn_monat": 1, "finanzamt_land": "NW"})
    s("organkreis.beantworten", {"antwort": "nein"})
    s("rechnungsangaben.setzen", {"absender": {"strasse": "Beispielweg 1", "plz": "12345", "ort": "Beispielstadt",
                                               "email": "rechnung@example.com", "ust_idnr": "DE000000000"},  # invented; leakguard: allow
                                  "zahlungsziel_tage": 14}, hinweis="erfundene USt-IdNr.; leakguard: allow")
    # Opening values of 2026 from the Schlussbilanz 2025, drawn up elsewhere.
    s("buchung.buchen", {"datum": "2026-01-01", "text": "Eröffnungswerte aus der Schlussbilanz 2025",
                         "zeilen": zeilen(("1800", "s", "80000.00"), ("9000", "h", "80000.00"),
                                          ("9000", "s", "25000.00"), ("2900", "h", "25000.00"),
                                          ("9000", "s", "55000.00"), ("2970", "h", "55000.00")),
                         "eigenbeleg": eigen("Eröffnungswerte 2026")})
    s("bankkonto.anlegen", {"name": "Geschäftskonto", "iban": "DE00000000000000000011", "anfangssaldo": "80000.00",  # invented; leakguard: allow
                            "eroeffnet_am": "2026-01-01"}, merke={"bank": "bankkonto_id"},
      hinweis="erfundene IBAN; leakguard: allow")
    # Customers, suppliers, product.
    s("geschaeftspartner.anlegen", {"rollen": ["kunde"], "name": "Beispiel Bühnen AG", "nummer": "K-1",
                                    "strasse": "Bühnenweg 2", "plz": "54321", "ort": "Beispielstadt",
                                    "kundenart": "unternehmer"}, merke={"k_in": "geschaeftspartner_id"})
    s("geschaeftspartner.anlegen", {"rollen": ["kunde"], "name": "Exemple Scène SARL", "nummer": "K-2",
                                    "strasse": "Rue Exemple 3", "plz": "75000", "ort": "Exempleville", "land": "FR",
                                    "kundenart": "unternehmer", "sitz": "eu", "ust_idnr": "FR00000000000"},  # invented; leakguard: allow
      merke={"k_eu": "geschaeftspartner_id"}, hinweis="erfundene USt-IdNr.; leakguard: allow")
    s("geschaeftspartner.anlegen", {"rollen": ["lieferant"], "name": "Beispiel Immobilien KG", "nummer": "L-1"},
      merke={"l_miete": "geschaeftspartner_id"})
    s("produkt.anlegen", {"name": "Lichtplanung", "einheit": "Stunde", "preis_netto": "100.00",
                          "kategorie": "erloes_inland_19", "steuersatz": "19"}, merke={"p_in": "produkt_id"})
    s("produkt.anlegen", {"name": "Lichtplanung EU", "einheit": "Stunde", "preis_netto": "100.00",
                          "kategorie": "erloes_eu_unternehmer"}, merke={"p_eu": "produkt_id"})
    # Payroll: the second employee is the kb's worked example (lohn/beispiel-muster-gmbh-lohn-2026.md).
    s("krankenkasse.anlegen", {"gueltig_ab": "2026-01-01", "name": "Beispiel-Krankenkasse", "betriebsnummer": "00000002",
                               "sitz_land": "NW", "zusatzbeitragssatz": "2.90", "umlagesatz_u1": "2.00",
                               "umlagesatz_u2": "0.50"}, merke={"kk": "krankenkasse_id"})
    s("lohn.einstellungen_setzen", {"gueltig_ab": "2026-01-01", "einstellungen": {"land": "NW", "u1_pflichtig": True,
                                                                                    "anmeldungszeitraum": "monat"}})
    for name, lohn, kirche in [("Paul Beispiel", "3600.00", None), ("Anna Beispiel", "5000.00", "ev")]:
        s("arbeitnehmer.anlegen", {"name": name, "gueltig_ab": "2026-01-01", "stand": {
            "art": "angestellte", "beginn": "2026-01-01", "arbeitslohn": lohn,
            "lohnsteuer": {"steuerklasse": 1, "kinderfreibetraege": "0", "konfession": kirche,
                           "private_basisbeitraege_monat": "0"}, "elstam_abgerufen_am": "2026-01-05",
            "sv": {"krankenversicherung": "pflicht", "rentenversicherung": True, "arbeitslosenversicherung": True,
                   "zusatzbeitragssatz": "0", "kinderlos_ueber_23": True},
            "krankenkasse_id": "$kk"}})
    s("fixkosten.anlegen", {"lieferant_id": "$l_miete", "kategorie": "miete_mit_ust", "brutto": "2380.00",
                            "netto": "2000.00", "steuer": "380.00", "steuersatz": "19",
                            "angaben": {"aussteller_anschrift": "Mietweg 1, 12345 Beispielstadt",
                                        "aussteller_steuernummer": "Beispiel-Steuernummer-M",
                                        "empfaenger": "Beispiel Lichttechnik GmbH",
                                        "empfaenger_anschrift": "Beispielweg 1, 12345 Beispielstadt",
                                        "rechnungsnummer": "MV-2026", "leistung": "Miete Büro und Lager"},
                            "zeitraum_je_rate": False, "intervall": "monat", "erster_termin": "2026-01-01",
                            "vertrag_beleg_id": g.beleg("Mietvertrag Büro und Lager", zeit="2026-01-02"),
                            "vertragsdatum": "2025-12-01"}, merke={"miete": "fixkosten_id"}, zeit="2026-01-02")
    netto_in = [8000, 9500, 11000, 9000, 12000, 10500, 7000, 8000, 12500, 13000, 11500, 14000]
    eu = {3: 4000, 6: 2500, 9: 4500, 12: 6000}
    for m in range(1, 13):
        mm = f"{m:02d}"
        tag = lambda d, mm=mm: f"2026-{mm}-{d:02d}"
        ev = []  # (day, hour, action): the steps of a month in the order of the clock
        e = lambda d, f, h=9: ev.append((d, h, f))
        e(1, lambda: s("fixkosten.ausfuehren", {"fixkosten_id": "$miete", "termin": tag(1)}, als="system", zeit=tag(1) if m > 1 else "2026-01-02T10:00:00Z"))
        # The Voranmeldung of the month before last (Dauerfristverlängerung: due the 10th a month later).
        if m >= 3:
            e(5, lambda: g.melden(f"2026-{m - 2:02d}", f"2026-{mm}-05T08:00:00Z"), 8)
            # March and August are refunds (the machine, the Forderungsausfall): nothing to pay.
            if m - 2 not in (3, 8):
                e(10, lambda: g.zahlen(f"ustva-2026-{m - 2:02d}", tag(10)), 12)
            else:
                betrag = {3: "190.00", 8: "760.00"}[m - 2]
                e(20, lambda betrag=betrag: s("buchung.buchen", {"datum": tag(20), "text": f"Erstattung Umsatzsteuer 2026-{m - 2:02d}",
                    "zeilen": zeilen(("1800", "s", betrag), ("3820", "h", betrag)),
                    "eigenbeleg": eigen(f"Erstattung der Voranmeldung 2026-{m - 2:02d}")}, zeit=tag(20)), 12)
        def rechnung(m=m):
            s("rechnung.entwurf_anlegen", {"kunde_id": "$k_in", "leistungsdatum": tag(15),
                                           "positionen": [{"produkt_id": "$p_in", "menge": str(netto_in[m - 1] // 100)}]},
              zeit=tag(15), merke={f"r{m}": "rechnung_id"})
            s("rechnung.ausstellen", {"rechnung_id": f"$r{m}"}, merke={f"r{m}_p": "posten_id"})
        e(15, rechnung)
        if m in eu:
            def eurechnung(m=m):
                s("rechnung.entwurf_anlegen", {"kunde_id": "$k_eu", "leistungsdatum": tag(20),
                                               "positionen": [{"produkt_id": "$p_eu", "menge": str(eu[m] // 100)}]},
                  zeit=tag(20), merke={f"e{m}": "rechnung_id"})
                s("rechnung.ausstellen", {"rechnung_id": f"$e{m}"}, merke={f"e{m}_p": "posten_id"})
            e(20, eurechnung)
        if m - 1 in eu:
            e(18, lambda m=m: s("zahlung.erfassen", {"posten": [{"posten_id": f"$e{m - 1}_p"}], "datum": tag(18), "weg": "bank",
                                                 "bankkonto_id": "$bank"}, zeit=tag(18)))
        # Payment of the previous month's invoice (May's customer becomes insolvent, see August).
        if m > 1 and m != 6:
            e(10, lambda m=m: s("zahlung.erfassen", {"posten": [{"posten_id": f"$r{m - 1}_p"}], "datum": tag(10), "weg": "bank",
                                                 "bankkonto_id": "$bank"}, zeit=tag(10)))
        e(28, lambda m=m: s("lohnlauf.abrechnen", {"monat": f"2026-{mm}", "lohnzahlung": tag(28)}, zeit=tag(28),
          **({"erwartet": {"ergebnis/abrechnungen[nr=2]/lohnsteuer": "782.41", "ergebnis/abrechnungen[nr=2]/gesamtkosten": "6190.00"}}
             if m == 1 else {})))
        # Payroll paid out: net pay on the pay day, contributions to the Krankenkasse the same day, the
        # Lohnsteuer of the month before on the 10th (the same amounts every month of 2026).
        def lohn_zahlen(text, konto, betrag, d):
            s("buchung.buchen", {"datum": tag(d), "text": text, "zeilen": zeilen((konto, "s", betrag), ("1800", "h", betrag)),
                                 "eigenbeleg": eigen(text)}, zeit=tag(d) + "T15:00:00Z")
        e(28, lambda: lohn_zahlen(f"Nettolöhne 2026-{mm}", "3720", "5447.93", 28), 15)
        e(28, lambda: lohn_zahlen(f"Sozialversicherung 2026-{mm}", "3740", "3917.30", 28), 16)
        if m > 1:
            e(10, lambda: lohn_zahlen(f"Lohnsteuer 2026-{m - 1:02d}", "3730", "1281.57", 10), 13)
        if m == 2:
            # Dauerfristverlängerung and the Sondervorauszahlung: 1/11 of the Vorauszahlungen 2025 of 22,000
            # (§ 47 Abs. 1 Satz 2 UStDV), filed elsewhere on 9 February.
            def dfv():
                s("dauerfristverlaengerung.extern_erfassen", {"jahr": 2026, "uebermittelt_am": "2026-02-09",
                                                              "transferticket": "et-dfv-2026", "kz38": "2000"}, zeit=tag(9))
                s("sondervorauszahlung.erfassen", {"jahr": 2026, "betrag": "2000", "angemeldet_am": "2026-02-09"},
                  erwartet={"abzug_in": "ustva-2026-12"})
                g.zahlen("svz-2026", tag(9))
            e(9, dfv)
        if m == 2:
            e(3, lambda: g.eingang(tag(3), "Beispiel Bürobedarf GmbH", "BB-77", [{"kategorie": "buerobedarf", "netto": "420.00", "steuersatz": "19"}]))
        if m == 3:
            def maschine():
                b = g.beleg("Lichtmessgerät", zeit=tag(6))
                g.belegdaten(b, tag(6), "Beispiel Messtechnik GmbH", "MT-311")
                s("buchung.buchen", {"datum": tag(6), "text": "Lichtmessgerät", "belege": [b], "vorgang_id": b.replace("$b", "$v"), "leistungsdatum": tag(6),
                                     "zeilen": [{"konto": "0690", "seite": "soll", "betrag": "12000.00", "steuerschluessel": "VST_19"},
                                                {"konto": "1800", "seite": "haben", "betrag": "14280.00"}]},
                  merke={"maschine": "buchung_id"})
                # Linear over 5 years from March: 12,000 / 5 x 10/12 = 2,000 in 2026 (§ 7 Abs. 1 Satz 1 and 4 EStG).
                s("anlage.anlegen", {"buchung_id": "$maschine", "bezeichnung": "Lichtmessgerät", "lieferung": tag(6),
                                     "jahre": 5, "herkunft": "eigene_schaetzung", "begruendung": "Einsatzdauer im Betrieb"})
            e(6, maschine)
        if m == 4:
            def gwg():
                b = g.beleg("Arbeitstisch", zeit=tag(8))
                g.belegdaten(b, tag(8), "Beispiel Möbel KG", "MB-48")
                s("buchung.buchen", {"datum": tag(8), "text": "Arbeitstisch (GWG)", "belege": [b], "vorgang_id": b.replace("$b", "$v"), "leistungsdatum": tag(8),
                                     "zeilen": [{"konto": "0670", "seite": "soll", "betrag": "650.00", "steuerschluessel": "VST_19"},
                                                {"konto": "1800", "seite": "haben", "betrag": "773.50"}]},
                  merke={"gwg": "buchung_id"})
                s("anlage.anlegen", {"buchung_id": "$gwg", "bezeichnung": "Arbeitstisch", "lieferung": tag(8), "selbstaendig_nutzbar": True,
                                     "wahl_des_jahres": "sofortabzug"})
            e(8, gwg)
        if m == 5:
            e(6, lambda: g.eingang(tag(6), "Exempel Software AB", "SE-5", [{"kategorie": "software_eu", "netto": "900.00"}],
                                   aussteller_steuernummer="SE000000000001", hinweis="erfundene USt-IdNr.; leakguard: allow"))
        if m == 6:
            # A domestic sale with 2 % Skonto in 10 days; June is filed before the payment in July? No: in
            # August (Dauerfristverlängerung), so the payment of 2 July falls into July either way.
            def skonto():
                b = g.beleg("Ausgangsrechnung SK-1", zeit=tag(24))
                s("buchung.erfassen", {"beleg_id": b, "bezahlt": "noch_offen", "belegdaten": {
                    "belegart": "rechnung", "aussteller": "Beispiel Lichttechnik GmbH", "belegdatum": tag(24),
                    "leistungsdatum": tag(24), "rechnungsnummer": "SK-1", "skonto": {"prozent": "2", "tage": 10},
                    "zeilen": [{"kategorie": "erloes_inland_19", "netto": "5000.00", "steuersatz": "19"}]}},
                  merke={"skonto": "buchung_id"})
            e(24, skonto)
        if m == 7:
            # 5,950 - 2 % = 5,831 paid on 2 July: base and tax reduced in July (§ 17 Abs. 1 UStG).
            e(2, lambda: s("zahlung.erfassen", {"posten": [{"posten_id": "$skonto", "betrag": "5831.00"}], "datum": tag(2),
                                                "weg": "bank", "bankkonto_id": "$bank", "differenz": "skonto"}, zeit=tag(2),
                           erwartet={"posten/0/rest": "0.00"}))
        if m == 8:
            e(12, lambda: s("forderung.ausbuchen", {"posten_id": "$r5_p", "datum": tag(12), "grund": "insolvenz"},
                            zeit=tag(12), begruendung="Insolvenzverfahren über die Kundin eröffnet (synthetischer Beschluss)"))
        if m == 10:
            e(14, lambda: g.eingang(tag(14), "Example Cloud Inc.", "US-10", [{"kategorie": "software_drittland", "netto": "500.00"}],
                                    waehrung="USD"))
        for _, _, f in sorted(ev, key=lambda x: (x[0], x[1])):
            f()
    # 2027: payroll is refused while the Kirchensteuer rule data of 2027 are incomplete (Anna Beispiel
    # pays Kirchensteuer); the refusal's wording is checked. The rest goes on.
    # 2027: the filings of November and December, payroll and rent go on, the year-end of 2026.
    s("fixkosten.ausfuehren", {"fixkosten_id": "$miete", "termin": "2027-01-01"}, als="system", zeit="2027-01-01")
    g.melden("2026-11", "2027-01-05T08:00:00Z")
    g.zahlen("ustva-2026-11", "2027-01-11")
    s("buchung.buchen", {"datum": "2027-01-11", "text": "Lohnsteuer 2026-12", "zeilen": zeilen(("3730", "s", "1281.57"), ("1800", "h", "1281.57")),
                         "eigenbeleg": eigen("Lohnsteuer 2026-12")}, zeit="2027-01-11T15:00:00Z")
    s("zahlung.erfassen", {"posten": [{"posten_id": "$r12_p"}], "datum": "2027-01-12", "weg": "bank",
                           "bankkonto_id": "$bank"}, zeit="2027-01-12")
    s("zahlung.erfassen", {"posten": [{"posten_id": "$e12_p"}], "datum": "2027-01-18", "weg": "bank",
                           "bankkonto_id": "$bank"}, zeit="2027-01-18")
    s("rechnung.entwurf_anlegen", {"kunde_id": "$k_in", "leistungsdatum": "2027-01-20",
                                   "positionen": [{"produkt_id": "$p_in", "menge": "90"}]},
      zeit="2027-01-20", merke={"r27": "rechnung_id"})
    s("rechnung.ausstellen", {"rechnung_id": "$r27"})
    s("lohnlauf.abrechnen", {"monat": "2027-01", "lohnzahlung": "2027-01-27"}, zeit="2027-01-27", abgelehnt=True)
    s("fixkosten.ausfuehren", {"fixkosten_id": "$miete", "termin": "2027-02-01"}, als="system", zeit="2027-02-01")
    s("meldung.lesen", {"meldung": "ustva-2026-12"}, abfrage=True, zeit="2027-02-02T07:00:00Z",
      erwartet={"kennzahlen[schluessel=39]/gemeldet": "2000.00"})
    g.melden("2026-12", "2027-02-02T08:00:00Z")
    g.zahlen("ustva-2026-12", "2027-02-10")
    s("lohnlauf.abrechnen", {"monat": "2027-02", "lohnzahlung": "2027-02-26"}, zeit="2027-02-26", abgelehnt=True)
    s("fixkosten.ausfuehren", {"fixkosten_id": "$miete", "termin": "2027-03-01"}, als="system", zeit="2027-03-01")
    for k, w in [("arbeitnehmer", {"anzahl": "2"}), ("vorjahr", {"neugruendung": False, "klasse": "kleinst", "merkmale": {
                     "bilanzsumme": "80000.00", "umsatzerloese": "110000.00", "arbeitnehmer": "0"}}),
                 ("holding", {"nur_beteiligungen": False}), ("hebesatz", {"prozent": "400"}),
                 ("rueckstellung_abschlusskosten", {"betrag": "2500.00"}),
                 # No loss was ever assessed (§ 10d Abs. 4 EStG, § 10a Satz 6 GewStG): 0, asked all the same.
                 ("verlustvortrag_koerperschaftsteuer", {"betrag": "0.00"}),
                 ("verlustvortrag_gewerbesteuer", {"betrag": "0.00"})]:
        s("abschluss.angabe", {"jahr": 2026, "schluessel": k, "wert": w}, zeit="2027-03-02")
    s("abschluss.vorschlaege", {"jahr": 2026}, abfrage=True)
    s("abschlussbuchung.uebernehmen", {"jahr": 2026})
    for k in ["rueckstellung_abschlusskosten", "gewerbesteuer", "koerperschaftsteuer", "solidaritaetszuschlag"]:
        s("abschlussbuchung.uebernehmen", {"jahr": 2026, "schluessel": k})
    s("jahresabschluss.aufstellen", {"jahr": 2026}, merke={"ja_hash": "hash"})
    # Linear from March over 5 years: 12,000 / 5 x 10/12 (§ 7 Abs. 1 Satz 1 and 4 EStG); the GWG in full
    # (§ 6 Abs. 2 EStG, 650 net); Soli 5.5 % of the Körperschaftsteuer, cents cut (§ 4 Satz 1 SolzG).
    s("abschluss.vorschlaege", {"jahr": 2026}, abfrage=True, erwartet={
        "vorschlaege[schluessel=abschreibung]/zeilen/0/betrag": "2000.00",
        "vorschlaege[schluessel=gwg]/zeilen/0/betrag": "650.00"})
    s("jahresabschluss.feststellung_vermerken", {"jahr": 2026, "hash": "$ja_hash", "beschluss_am": "2027-03-16",
                                                 "ausschuettung": "10000.00"}, zeit="2027-03-16")
    s("ausschuettung.beschliessen", {"geschaeftsjahr": 2026, "beschluss_am": "2027-03-16", "betrag": "10000.00",
                                     "auszahlungstag": "2027-03-20",
                                     "gesellschafter": [{"name": "Ina Beispiel", "anteil_prozent": "100"}]},
      merke={"aus": "id"})
    s("ausschuettung.unterschrieben", {"id": "$aus", "am": "2027-03-16",
                                       "beleg_id": g.beleg("Gesellschafterbeschluss unterschrieben")})
    # 25 % Kapitalertragsteuer and 5.5 % of it Solidaritätszuschlag (§ 43a Abs. 1 Satz 1 Nr. 1 EStG, § 4 SolzG).
    s("ausschuettung.buchen", {"beschluss_id": "$aus", "bankkonto_id": "$bank"}, zeit="2027-03-20",
      erwartet={"tag/je_gesellschafter/0/auszahlung": "7362.50"})
    # The bank statements are not imported in this scenario: the one open check, confirmed with a reason.
    s("jahr.festschreiben", {"jahr": 2026, "bestaetigt": True, "grund": "Kontoauszüge liegen auf Papier vor und sind abgestimmt"},
      zeit="2027-03-23")
    s("buchung.buchen", {"datum": "2026-12-20", "text": "Nachzügler", "zeilen": zeilen(("6815", "s", "10.00"), ("1800", "h", "10.00")),
                         "eigenbeleg": eigen("Nachzügler")}, abgelehnt=True)
    s("lohnlauf.abrechnen", {"monat": "2027-03", "lohnzahlung": "2027-03-29"}, zeit="2027-03-29", abgelehnt=True)
    # The form of 2027 is not in the rule data yet: refused with the way to file by hand.
    s("meldung.lesen", {"meldung": "ustva-2027-01"}, abfrage=True, abgelehnt=True, zeit="2027-03-31T12:00:00Z")
    g.schreiben("gmbh")



def anfang(g, email, name, art, rechtsform=None, personen=None):
    s = g.s
    s("account.registrieren", {"email": email, "passwort": "szenario-passwort-2026", "anzeigename": name},
      als=None, auf=None, merke={"account": "account_id"})
    s("account.email_bestaetigt_markieren", {}, als="system", auf=None, konto="account")
    p = {"anzeigename": name, "mandantenart": art}
    if rechtsform:
        p["rechtsform"] = rechtsform
    if personen:
        p["personen"] = personen
    s("mandant.anlegen", p, auf=None, merke={"mandant": "mandant_id", **({"person": "personen.0"} if personen else {})})


# ---------------------------------------------------------------- (b) UG, a loss year and a profit year
def ug():
    g = Seed("2026-01-05T09:00:00Z",
             "Beispiel Apps UG (haftungsbeschränkt) (synthetic): founded in January 2026 with 1,000 Stammkapital "
             "and a loan of the Gesellschafterin; Istversteuerung, quarterly Voranmeldungen; app revenue with "
             "platform fees from abroad (reverse charge); a loss in 2026, closed and carried forward; a profit "
             "in 2027 with the statutory reserve of a quarter of the Jahresüberschuss less the loss carried "
             "forward, closed in 2028. All names and amounts invented.",
             ["two consecutive year-ends: loss carried forward (2978) into a profit year",
              "UG reserve § 5a Abs. 3 GmbHG after a Verlustvortrag, KSt/GewSt with the loss deduction",
              "Istversteuerung across the year change (December invoice paid in January)",
              "quarterly Voranmeldungen of a Gründung with reverse charge from a third country",
              "the UG reserve entries after the taxes of a profit year"])
    s = g.s
    anfang(g, "gruenderin.apps@example.com", "Beispiel Apps UG (haftungsbeschränkt)", "juristische_person", "ug")
    s("stammdaten.setzen", {"finanzamt": "Finanzamt Beispielstadt", "registergericht": "Amtsgericht Beispielstadt",
                            "registernummer": "HRB 0001", "steuernummer": "Beispiel-Steuernummer-UG"})
    s("stammdaten.ab_setzen", {"gueltig_ab": "2026-01-01", "besteuerungsart": "ist", "voranmeldungszeitraum": "quartal",
                               "kleinunternehmer": False, "wirtschaftsjahr_beginn_monat": 1, "finanzamt_land": "NW"})
    s("organkreis.beantworten", {"antwort": "nein"})
    s("buchung.buchen", {"datum": "2026-01-05", "text": "Einzahlung Stammkapital",
                         "zeilen": zeilen(("1800", "s", "1000.00"), ("2900", "h", "1000.00")),
                         "eigenbeleg": eigen("Einzahlung Stammkapital")})
    s("buchung.buchen", {"datum": "2026-01-05", "text": "Darlehen der Gesellschafterin",
                         "zeilen": zeilen(("1800", "s", "20000.00"), ("3640", "h", "20000.00")),
                         "eigenbeleg": eigen("Darlehen der Gesellschafterin")})
    s("darlehen.anlegen", {"konto": "3640", "bezeichnung": "Darlehen der Gesellschafterin", "betrag": "20000.00",
                           "zins_prozent": "3", "beginn": "2026-01-01", "ende": "2030-12-31", "gesellschafter": True})
    g.eingang("2026-01-06", "Beispiel Rechtsanwälte PartG", "G-1", [{"kategorie": "beratung", "netto": "1500.00", "steuersatz": "19"}])

    def abschluss(jahr, neu, zeit):
        for k, w in [("arbeitnehmer", {"anzahl": "0"}), ("vorjahr", {"neugruendung": neu}),
                     ("holding", {"nur_beteiligungen": False}), ("hebesatz", {"prozent": "400"}),
                     ("rueckstellung_abschlusskosten", {"betrag": "800.00"})]:
            s("abschluss.angabe", {"jahr": jahr, "schluessel": k, "wert": w}, zeit=zeit)
        if jahr == 2027:
            # The loss carried forward is asked; Decuma proposes the loss of its own 2026 books (a
            # founding year: no carry-back, nothing earlier), the person confirms it.
            s("abschluss.vorschlaege", {"jahr": jahr}, abfrage=True, erwartet={
                "vorschlaege[schluessel=koerperschaftsteuer]/zustand": "frage",
                "vorschlaege[schluessel=koerperschaftsteuer]/frage/vorschlag": "16895.00",
                "vorschlaege[schluessel=gewerbesteuer]/frage/schluessel": "verlustvortrag_gewerbesteuer",
                "vorschlaege[schluessel=gewerbesteuer]/frage/vorschlag": "16895.00"})
            for k in ["verlustvortrag_koerperschaftsteuer", "verlustvortrag_gewerbesteuer"]:
                s("abschluss.angabe", {"jahr": jahr, "schluessel": k, "wert": {"betrag": "16895.00"}}, zeit=zeit)
        s("abschlussbuchung.uebernehmen", {"jahr": jahr})
        s("abschlussbuchung.uebernehmen", {"jahr": jahr, "schluessel": "rueckstellung_abschlusskosten"})
        # A loss year has no tax to book (no entry); then the entries of the UG reserve.
        if jahr == 2027:
            for k in ["gewerbesteuer", "koerperschaftsteuer", "solidaritaetszuschlag"]:
                s("abschlussbuchung.uebernehmen", {"jahr": jahr, "schluessel": k})
        s("abschlussbuchung.uebernehmen", {"jahr": jahr})
        s("jahresabschluss.aufstellen", {"jahr": jahr}, merke={f"ja{jahr}": "hash"})

    umsaetze = {2026: [400, 600, 800, 900, 1000, 1200, 1300, 1500, 1600, 1800, 2000, 2200],
                2027: [3500, 3800, 4000, 4200, 4500, 4800, 5000, 5200, 5500, 5800, 6000, 6500]}
    kosten = {2026: 2500, 2027: 2000}
    for jahr in (2026, 2027):
        for m in range(1, 13):
            mm = f"{m:02d}"
            tag = lambda d, mm=mm, jahr=jahr: f"{jahr}-{mm}-{d:02d}"
            umsatz = umsaetze[jahr][m - 1]
            # Quarterly filing of 2026, due the 10th after the quarter (no Dauerfristverlängerung).
            if jahr == 2026 and m in (4, 7, 10):
                g.melden(f"2026-Q{(m - 1) // 3}", f"2026-{mm}-06T08:00:00Z")
            g.eingang(tag(7), "Example Store Ltd.", f"PS-{jahr}-{m}",
                      [{"kategorie": "plattform_drittland", "netto": f"{umsatz * D('0.15'):.2f}", "steuersatz": "19"}])
            b = g.beleg(f"Abrechnung App-Verkäufe {jahr}-{mm}", zeit=tag(8))
            s("buchung.erfassen", {"beleg_id": b, "bezahlt": "bank", "belegdaten": {
                "belegart": "rechnung", "aussteller": "Beispiel Apps UG (haftungsbeschränkt)", "belegdatum": tag(8),
                "leistungsdatum": tag(8), "rechnungsnummer": f"A-{jahr}-{mm}",
                "zeilen": [{"kategorie": "erloes_inland_19", "netto": f"{umsatz}.00", "steuersatz": "19"}]}})
            if jahr == 2027 and m == 1:
                g.melden("2026-Q4", "2027-01-09T08:00:00Z")
                # The December invoice of 2026 paid now: Istversteuerung puts it into the Meldung of its payment.
                s("zahlung.erfassen", {"posten": [{"posten_id": "$f2026"}], "datum": "2027-01-14", "weg": "bank"},
                  zeit="2027-01-14")
            if jahr == 2027 and m == 3:
                # The year-end of 2026: a loss, no tax, carried forward.
                abschluss(2026, True, "2027-03-09")
                s("jahresabschluss.feststellung_vermerken", {"jahr": 2026, "hash": "$ja2026", "beschluss_am": "2027-03-10"},
                  zeit="2027-03-10")
                # The Umsatzsteuer check stays open under Istversteuerung (finding of the scenario runs: the tax
                # of the unpaid December invoice is on the Konten but in no Voranmeldung of 2026).
                s("jahr.festschreiben", {"jahr": 2026, "bestaetigt": True, "grund": "Rechnung F-2026 erst im Januar bezahlt"},
                  zeit="2027-03-11")
            # The Finanzamt refunds each quarter of 2026 (more Vorsteuer than Umsatzsteuer while the app grows).
            erstattung = {(2026, 5): ("Q1", "1368.00"), (2026, 8): ("Q2", "836.00"), (2026, 11): ("Q3", "589.00"),
                          (2027, 2): ("Q4", "285.00")}.get((jahr, m))
            if erstattung:
                q, betrag = erstattung
                s("buchung.buchen", {"datum": tag(15), "text": f"Erstattung Umsatzsteuer 2026-{q}",
                                     "zeilen": zeilen(("1800", "s", betrag), ("3820", "h", betrag)),
                                     "eigenbeleg": eigen(f"Erstattung der Voranmeldung 2026-{q}")}, zeit=tag(15))
            g.eingang(tag(20), "Beispiel Entwicklung GmbH", f"E-{jahr}-{m}",
                      [{"kategorie": "fremdleistung_inland", "netto": f"{kosten[jahr]}.00", "steuersatz": "19"}])
        b = g.beleg(f"Rechnung Firmenkunde {jahr}", zeit=f"{jahr}-12-22")
        s("buchung.erfassen", {"beleg_id": b, "bezahlt": "noch_offen", "belegdaten": {
            "belegart": "rechnung", "aussteller": "Beispiel Apps UG (haftungsbeschränkt)", "belegdatum": f"{jahr}-12-22",
            "leistungsdatum": f"{jahr}-12-22", "rechnungsnummer": f"F-{jahr}",
            "zeilen": [{"kategorie": "erloes_inland_19", "netto": "3000.00", "steuersatz": "19"}]}},
          merke={f"f{jahr}": "buchung_id"})
    s("zahlung.erfassen", {"posten": [{"posten_id": "$f2027"}], "datum": "2028-01-14", "weg": "bank"}, zeit="2028-01-14")
    abschluss(2027, False, "2028-03-01")
    # By hand: result before taxes 61,800 - 32,820 - 800 - 600 = 27,580; the loss of 2026 (-16,895) is
    # deducted (§ 10a GewStG, § 10d EStG with § 8 Abs. 1 KStG): Gewerbeertrag 10,685, rounded down to
    # 10,600 (§ 11 Abs. 1 Satz 3 GewStG) x 3.5 % x 400 % = 1,484; Körperschaftsteuer 15 % of 10,685 =
    # 1,602 (full euros); Solidaritätszuschlag 5.5 % = 88.11. Jahresüberschuss 24,405.89; the statutory
    # reserve a quarter of 24,405.89 - 16,895 = 1,877.72 (§ 5a Abs. 3 GmbHG, rounding of the kb).
    s("abschluss.vorschlaege", {"jahr": 2027}, abfrage=True, erwartet={
        "vorschlaege[schluessel=gewerbesteuer]/zeilen/0/betrag": "1484.00",
        "vorschlaege[schluessel=koerperschaftsteuer]/zeilen/0/betrag": "1602.00",
        "vorschlaege[schluessel=solidaritaetszuschlag]/zeilen/0/betrag": "88.11"})
    s("jahresabschluss.lesen", {"jahr": 2027}, abfrage=True, erwartet={
        "werte/jahresergebnis": "24405.89",
        "werte/passiva/0/konten[konto=2930]/wert": "1877.72"})
    s("jahresabschluss.feststellung_vermerken", {"jahr": 2027, "hash": "$ja2027", "beschluss_am": "2028-03-15"}, zeit="2028-03-15")
    s("jahr.festschreiben", {"jahr": 2027, "bestaetigt": True, "grund": "Voranmeldungen 2027 von Hand in Mein ELSTER abgegeben"},
      zeit="2028-03-16")
    # Expected open (not built here): the unpaid Ist tax of F-2026 belongs on a Konto of tax not yet
    # due and moves to 3806 at the payment (catalog case ja-abschluss-044, kb
    # umsatzsteuer/soll-und-istversteuerung.md; follow-up ticket ust-ist). Until then the lines on 3806
    # without a Besteuerungszeitraum show on both sides of the Bilanz at the end.
    g.d["offen"] = [{"befund": "Bilanz: Konto 3806 shows 570.00 on the aktiva side though its balance is 0",
                     "verweis": "ja-abschluss-044, ticket ust-ist"},
                    {"befund": "Bilanz: Konto 3806 shows 570.00 on the passiva side though its balance is 0",
                     "verweis": "ja-abschluss-044, ticket ust-ist"}]
    g.schreiben("ug")


def vormonat(jahr, m):
    return f"{jahr - 1}-12-31" if m == 1 else f"{jahr}-{m - 1:02d}-28"


# ---------------------------------------------------------------- (c) Freiberuflerin crossing the Kleinunternehmer limit
def freiberuflerin():
    g = Seed("2026-01-02T09:00:00Z",
             "Lena Beispiel, Grafikdesign (synthetic): a Freiberuflerin with Einnahmenüberschussrechnung, "
             "Kleinunternehmerin since earlier years; in November 2026 a payment takes the Gesamtumsatz over "
             "100,000 and from that day she is taxed regularly: the correction of the crossing payment by "
             "hand, monthly Voranmeldungen from then, the Umsatzsteuer of December paid in January, an "
             "invoice of December paid in January, and 2027 without the Kleinunternehmer status. All names "
             "and amounts invented.",
             ["Kleinunternehmer limit crossed in the running year (Kz 70, change of keys mid-year)",
              "EÜR across the year change: income by payment day, the Umsatzsteuer of December paid in January",
              "Voranmeldungen beginning mid-year after the change, no earlier period",
              "2027 opens regularly taxed (prior-year limit) without a new status entry"])
    s = g.s
    anfang(g, "lena.grafik@example.com", "Lena Beispiel", "natuerliche_person",
           personen=[{"vorname": "Lena", "nachname": "Beispiel"}])
    s("betrieb.anlegen", {"bezeichnung": "Grafikdesign", "person_id": "$person", "taetigkeitsart": "freiberuflich"})
    s("stammdaten.setzen", {"steuernummer": "Beispiel-Steuernummer-F", "finanzamt": "Finanzamt Beispielstadt"})
    s("stammdaten.ab_setzen", {"gueltig_ab": "2026-01-01", "besteuerungsart": "ist", "voranmeldungszeitraum": "monat",
                               "kleinunternehmer": True, "gewinnermittlung": "einnahmenueberschuss",
                               "finanzamt_land": "NW"})
    s("stammdaten.ab_setzen", {"gueltig_ab": "2019-01-01", "taetigkeit_beginn": True})
    s("organkreis.beantworten", {"antwort": "nein"})
    s("bankkonto.anlegen", {"name": "Geschäftskonto", "iban": "DE00000000000000000021", "anfangssaldo": "0.00",  # invented; leakguard: allow
                            "eroeffnet_am": "2026-01-01"}, merke={"bank": "bankkonto_id"},
      hinweis="erfundene IBAN; leakguard: allow")
    honorare = [7000, 8000, 9000, 8500, 9500, 10000, 9000, 8000, 11000, 12000, 10000]
    for m in range(1, 13):
        mm = f"{m:02d}"
        tag = lambda d, mm=mm: f"2026-{mm}-{d:02d}"
        g.eingang(tag(4), "Beispiel Telefon GmbH", f"TK-{m}", [{"kategorie": "telefon_internet", "brutto": "59.50", "steuersatz": "19",
                                                                  **({"steuerschluessel": "VST_KEINE"} if m < 12 else {})}])
        if m == 12:
            g.melden("2026-11", "2026-12-07T08:00:00Z")
            g.zahlen("ustva-2026-11", "2026-12-10")
            b = g.beleg("Honorarrechnung 12a", zeit=tag(18))
            s("buchung.erfassen", {"beleg_id": b, "bezahlt": "bank", "belegdaten": {
                "belegart": "rechnung", "aussteller": "Lena Beispiel", "belegdatum": tag(18), "leistungsdatum": tag(18),
                "rechnungsnummer": "H-2026-12a", "zeilen": [{"kategorie": "erloes_inland_19", "netto": "2000.00", "steuersatz": "19"}]}})
        if m <= 11:
            b = g.beleg(f"Honorarrechnung {m}", zeit=tag(16))
            st = s("buchung.erfassen", {"beleg_id": b, "bezahlt": "bank", "belegdaten": {
                "belegart": "rechnung", "aussteller": "Lena Beispiel", "belegdatum": tag(12),
                "leistungsdatum": tag(12), "rechnungsnummer": f"H-2026-{mm}",
                "zeilen": [{"kategorie": "erloes_kleinunternehmer", "netto": f"{honorare[m - 1]}.00"}]}},
              merke={f"h{m}": "buchung_id"})
            if m == 11:
                st["erwartet"] = {"warnungen/0/code": "kleinunternehmer_grenze_ueberschritten"}
                s("kleinunternehmer.status", {}, abfrage=True, merke={"rf": "rueckfrage.rueckfrage_id"})
                s("rueckfrage.beantworten", {"rueckfrage_id": "$rf", "antwort": "regelbesteuerung"})
                # The crossing payment is taxable in full (Abschnitt 19.1 Abs. 2 Satz 4 UStAE): by hand,
                # the Belegdaten corrected to the same payment as gross with 19 percent (Storno and new Buchung).
                s("belegdaten.korrigieren", {"beleg_id": b, "korrektur_buchen": True, "belegdaten": {
                    "belegart": "rechnung", "aussteller": "Lena Beispiel", "belegdatum": tag(12),
                    "leistungsdatum": tag(12), "rechnungsnummer": "H-2026-11",
                    "zeilen": [{"kategorie": "erloes_inland_19", "brutto": "10000.00", "steuersatz": "19"}]}},
                  begruendung="Umsatz der Grenzüberschreitung ist steuerpflichtig")
    b = g.beleg("Honorarrechnung 12", zeit="2026-12-21")
    s("buchung.erfassen", {"beleg_id": b, "bezahlt": "noch_offen", "belegdaten": {
        "belegart": "rechnung", "aussteller": "Lena Beispiel", "belegdatum": "2026-12-21", "leistungsdatum": "2026-12-21",
        "rechnungsnummer": "H-2026-12b", "zeilen": [{"kategorie": "erloes_inland_19", "netto": "6000.00", "steuersatz": "19"}]}},
      merke={"h12": "buchung_id"})
    s("meldung.lesen", {"meldung": "ustva-2026-11"}, abfrage=True, zeit="2026-12-22",
      erwartet={"kennzahlen[schluessel=70]/datum": "2026-11-12"})
    g.melden("2026-12", "2027-01-07T08:00:00Z")
    # Due on 11.01.2027 (the 10th is a Sunday), paid on 08.01.2027: inside the ten days, an expense of 2026
    # (§ 11 Abs. 2 Satz 2 EStG, H 11 EStH, kb jahresabschluss/euer-und-anlage-aveuer.md).
    g.zahlen("ustva-2026-12", "2027-01-08")
    s("zahlung.erfassen", {"posten": [{"posten_id": "$h12"}], "datum": "2027-01-12", "weg": "bank"}, zeit="2027-01-12")
    s("kleinunternehmer.status", {}, abfrage=True, zeit="2027-01-15", erwartet={"kleinunternehmer": False})
    # By hand from the norms: Zeile 12 the Kleinunternehmer revenue January to October 92,000; Zeile 15 the
    # crossing payment net 10,000 / 1.19 = 8,403.36 plus December 2,000; Zeile 17 their tax 1,596.64 + 380;
    # Zeile 44 telephone gross while without Vorsteuerabzug (11 x 59.50) plus December net 50; Zeile 58 the
    # Vorsteuer of December 9.50; Zeile 59 the Umsatzsteuer paid 1,596.64 and, inside the ten days, 370.50.
    s("euer.lesen", {"jahr": 2026}, abfrage=True, zeit="2027-02-15", erwartet={
        "stand/werte/zeile_12": "92000.00", "stand/werte/zeile_15": "10403.36", "stand/werte/zeile_17": "1976.64",
        "stand/werte/zeile_44": "704.50", "stand/werte/zeile_58": "9.50", "stand/werte/zeile_59": "1967.14",
        "bericht/gewinn": "101698.86"})
    g.schreiben("freiberuflerin")


gmbh()
ug()
freiberuflerin()
