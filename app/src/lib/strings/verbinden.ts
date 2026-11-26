// Texts of the consent screen for apps connected over OAuth (remote MCP, ADR 0046), German and English.
type Entry = { de: string; en: string; quelle?: string }

export const VERBINDEN = {
  'verbinden.titel': { de: '{app} mit Decuma verbinden', en: 'Connect {app} to Decuma' },
  'verbinden.text': { de: '{app} möchte über MCP mit deinen Büchern arbeiten. Die App handelt wie ein API-Schlüssel von dir: nur für {m_def_akk}, den du hier wählst, und nur mit den Rechten, die du hier gibst.', en: '{app} wants to work with your books over MCP. The app acts like an API-Schlüssel of yours: only for the {m} you choose here, and only with the rights you give here.' },
  'verbinden.text.einer': { de: '{app} möchte über MCP mit deinen Büchern arbeiten. Die App handelt wie ein API-Schlüssel von dir: nur für {m_pos_akk} und nur mit den Rechten, die du hier gibst.', en: '{app} wants to work with your books over MCP. The app acts like an API-Schlüssel of yours: only for {m_pos_nom}, and only with the rights you give here.' },
  'verbinden.herkunft': { de: 'Die Angaben der App kommen von {host}.', en: 'The app\'s details come from {host}.' },
  'verbinden.selbst': { de: 'Den Namen hat die App selbst angegeben.', en: 'The app gave its name itself.' },
  'verbinden.ziel': { de: 'Nach deiner Antwort geht es weiter zu {host}.', en: 'After your answer you continue to {host}.' },
  'verbinden.lokal': { de: 'Die Antwort geht an ein Programm auf diesem Computer. Verbinde nur, wenn du die Verbindung gerade selbst gestartet hast.', en: 'The answer goes to a program on this computer. Connect only if you started the connection yourself just now.' },
  'verbinden.mandant': { de: '{M}', en: '{M}' },
  'verbinden.rechte': { de: 'Was die App darf', en: 'What the app may do' },
  'verbinden.lesen': { de: 'Nur lesen', en: 'Read only' },
  'verbinden.schreiben': { de: 'Lesen und selbst handeln bei', en: 'Read and act on its own for' },
  'verbinden.nie': { de: 'Eine Freigabe an das Finanzamt und alles, was deinen zweiten Faktor braucht, bleibt immer bei dir.', en: 'A Freigabe to the Finanzamt and everything that needs your second factor always stays with you.' },
  'verbinden.widerruf': { de: 'Du siehst und trennst verbundene Apps unter Konto > Automatisierung > Schnittstellen.', en: 'You see and disconnect connected apps under Account > Automation > Interfaces.' },
  'verbinden.erlauben': { de: 'Verbinden', en: 'Connect' },
  'verbinden.ablehnen': { de: 'Ablehnen', en: 'Decline' },
  'verbinden.fehler': { de: 'Diese Anfrage lässt sich nicht verbinden.', en: 'This request cannot be connected.' },
  'cli.remote': { de: 'MCP-Adresse', en: 'MCP address' },
  'cli.remote_schluessel': { de: 'MCP mit Schlüssel', en: 'MCP with key' },
  'cli.remote.text': { de: 'Trag die MCP-Adresse in deiner KI-App als eigenen Connector ein (Claude: Einstellungen > Connectors, ChatGPT: Entwicklermodus). Du meldest dich dann bei Decuma an und wählst {m_def_akk} und was die App darf.', en: 'Enter the MCP address in your AI app as a custom connector (Claude: Settings > Connectors, ChatGPT: developer mode). You then sign in to Decuma and choose the {m} and what the app may do.' },
  'cli.remote.text.einer': { de: 'Trag die MCP-Adresse in deiner KI-App als eigenen Connector ein (Claude: Einstellungen > Connectors, ChatGPT: Entwicklermodus). Du meldest dich dann bei Decuma an und wählst, was die App darf.', en: 'Enter the MCP address in your AI app as a custom connector (Claude: Settings > Connectors, ChatGPT: developer mode). You then sign in to Decuma and choose what the app may do.' },
  'schluessel.app': { de: 'verbundene App', en: 'connected app' },
} satisfies Record<string, Entry>
