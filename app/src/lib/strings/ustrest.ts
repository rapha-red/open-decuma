// Texts of the receipt day when catching up, the XML of a PDF Rechnung, the wait for a corrected
// incoming invoice and the limits of the duty to keep books, German and English.
type Entry = { de: string; en: string; quelle?: string }

export const USTREST = {
  'erfassen.erhalten.vorschlag': { de: 'Belegdatum übernehmen', en: 'Use the invoice date' },
  'erfassen.erhalten.vorschlag.tip': { de: 'Nur wenn die Rechnung an diesem Tag bei dir war. Sonst trag den Tag ein, an dem sie kam.', en: 'Only if the invoice reached you on that day. Otherwise enter the day it came.' },
  'erfassen.warten': { de: 'Auf die berichtigte Rechnung warten', en: 'Wait for the corrected invoice' },
  'erfassen.warten.l': { de: 'Gebucht ohne Vorsteuer. Wenn die berichtigte Rechnung da ist, trägst du ihren Eingang ein.', en: 'Booked without Vorsteuer. When the corrected invoice arrives, you enter its receipt.' },
  'besitz.titel': { de: 'Rechnungseingang bestätigen', en: 'Confirm the receipt of invoices' },
  'besitz.zeile': { de: 'Bei diesen Belegen bestimmt ein Tag den Zeitraum der Vorsteuer, den nur du kennst: wann die Rechnung bei dir war, oder bei einem Kassenbon oder Fahrausweis ohne Leistungsdatum, wann die Leistung erbracht wurde. Vorgeschlagen ist das Belegdatum; es gilt, wenn du es bestätigst.', en: 'For these Belege a day only you know decides the period of the Vorsteuer: when the invoice reached you, or for a receipt or ticket without a day of the supply, when the supply was made. The invoice date is proposed; it counts once you confirm it.' },
  'besitz.zeitraum': { de: 'Zeitraum', en: 'Period' },
  'besitz.bestaetigen': { de: 'Auswahl bestätigen', en: 'Confirm the selection' },
  'besitz.bestaetigt': { de: 'Rechnungseingang bestätigt.', en: 'Receipt confirmed.' },
  're.xml': { de: 'Als XRechnung herunterladen', en: 'Download as XRechnung' },
  're.als_e_rechnung': { de: 'Als E-Rechnung berichtigen', en: 'Correct as e-invoice' },
  're.als_e_rechnung.angelegt': { de: 'Berichtigung als E-Rechnung angelegt. Prüfe sie und stelle sie aus.', en: 'Correction as e-invoice created. Check it and issue it.' },
  'er.wartet': { de: 'Wartet auf berichtigte Rechnung', en: 'Waits for the corrected invoice' },
  'er.berichtigung': { de: 'Berichtigte Rechnung eingegangen', en: 'Corrected invoice received' },
  'er.berichtigung.angaben': { de: 'Was die berichtigte Rechnung ergänzt oder ändert. Leere Felder bleiben, wie erfasst.', en: 'What the corrected invoice adds or changes. Empty fields stay as captured.' },
  'er.angabe.aussteller_anschrift': { de: 'Anschrift des Ausstellers', en: "Issuer's address" },
  'er.angabe.aussteller_steuernummer': { de: 'Steuernummer oder USt-IdNr. des Ausstellers', en: "Issuer's Steuernummer or USt-IdNr." },
  'er.angabe.empfaenger': { de: 'Leistungsempfänger', en: 'Recipient' },
  'er.angabe.empfaenger_anschrift': { de: 'Anschrift des Leistungsempfängers', en: "Recipient's address" },
  'er.angabe.leistung': { de: 'Menge und Art der Leistung', en: 'Quantity and kind of the service' },
  'er.berichtigung.zugang': { de: 'Eingegangen am', en: 'Received on' },
  'er.berichtigung.ok': { de: 'Vorsteuer gebucht für {zeitraum}.', en: 'Vorsteuer booked for {zeitraum}.' },
  'euer.mitteilung': { de: 'Mitteilung des Finanzamts zur Buchführungspflicht', en: "Finanzamt's notice of the duty to keep books" },
  'euer.mitteilung.tip': { de: 'Das Datum der Bekanntgabe. Ab dem folgenden Wirtschaftsjahr führst du Bücher statt der Einnahmenüberschussrechnung.', en: 'The day it was announced. From the following Wirtschaftsjahr you keep books instead of the Einnahmenüberschussrechnung.' },
  'euer.mitteilung.speichern': { de: 'Datum speichern', en: 'Save the date' },
} satisfies Record<string, Entry>
