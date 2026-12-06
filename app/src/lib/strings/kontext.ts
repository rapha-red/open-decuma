// Texts of the Mandant's context (master_data.set context), German and English.
type Entry = { de: string; en: string; quelle?: string }

export const KONTEXT = {
  'kontext.firma': { de: 'Worum geht es bei diesem Unternehmen?', en: 'What is this business about?' },
  'kontext.privat': { de: 'Beruf und Situation', en: 'Profession and situation' },
  'kontext.optional': { de: '(optional)', en: '(optional)' },
  'kontext.hinweis': { de: 'Agenten und der Chat lesen das, um deine Belege richtig zu verstehen.', en: 'Agents and the chat read this to understand your Belege correctly.' },
  'kontext.platzhalter.firma': { de: 'z. B. Onlinehandel mit Werkzeug; Lieferanten: Großhändler; Kunden: Handwerksbetriebe', en: 'e.g. online shop for tools; suppliers: wholesalers; customers: trades businesses' },
  'kontext.platzhalter.privat': { de: 'z. B. angestellte Lehrerin, nebenbei Vermietung einer Wohnung', en: 'e.g. employed teacher, also lets one flat' },
} satisfies Record<string, Entry>
