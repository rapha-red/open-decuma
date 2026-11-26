// Texts of the shell area (prototype alignment): command field of the Startseite, Zu erledigen,
// Scannen, notification centre, Verlauf, Suche, Mehr. Same shape as strings.ts.
export const SHELL = {
  // Startseite: tabs and loading
  'start.tab.suche': { de: 'Suche und Befehle', en: 'Search and commands' },
  'start.tab.scannen.tip': { de: 'Belege fotografieren oder hochladen. Danach liegen sie im Eingang.', en: 'Photograph or upload Belege. Afterwards they are in the Inbox.' },
  'start.tab.erledigen.tip': { de: 'Das Dringendste steht oben: erst Rückfragen, dann Vorschläge, dann Neues.', en: 'Most urgent first: Rückfragen, then Vorschläge, then new items.' },
  'start.verlauf.tip': { de: 'Wer was getan hat und warum: du, eine Regel, ein API-Schlüssel oder ein Berater.', en: 'Who did what and why: you, a Regel, an API-Schlüssel or a Berater.' },
  'start.laedt': { de: 'Wird geladen', en: 'Loading' },
  'start.fristen.ueberfaellig': { de: '{n} überfällige Fristen', en: '{n} overdue Fristen' },
  'start.fristen.seit': { de: 'seit', en: 'since' },
  'start.fristen.laedt': { de: 'Fristen werden geladen', en: 'Loading the Fristen' },

  // the one field of the Startseite (D-155, D-166, D-011)
  'cmd.label': { de: 'Eingabe', en: 'Input' },
  'cmd.ph': { de: 'Suchen, Befehl eingeben oder Beleg hierher ziehen', en: 'Search, type a command or drop a Beleg here' },
  'cmd.ph.m': { de: 'Suchen oder Befehl', en: 'Search or command' },
  'cmd.tip': { de: 'Sucht in deinen Vorgängen, Belegen und Buchungen und führt Befehle aus.', en: 'Searches your Vorgänge, Belege and Buchungen and runs commands.' },
  'cmd.quiet': { de: 'Fragen und das automatische Lesen von Belegen gibt es in den gehosteten Tarifen.', en: 'Questions and automatic reading of Belege come with the hosted plans.' },
  'cmd.suchen': { de: 'Suchen', en: 'Search' },
  'cmd.befehl': { de: 'Befehl', en: 'Command' },
  'cmd.alle': { de: 'Alle Treffer für „{q}“ ansehen', en: 'View all results for "{q}"' },
  'cmd.ablegen': { de: 'Loslassen, dann wählst du im Scannen, was damit geschieht.', en: 'Release to continue in Scan.' },
  'cmd.c.eingang': { de: 'Eingang öffnen', en: 'Open the Inbox' },
  'cmd.c.scannen': { de: 'Beleg scannen', en: 'Scan a Beleg' },
  'cmd.c.erledigen': { de: 'Zu erledigen öffnen', en: 'Open To do' },
  'cmd.c.rechnungen': { de: 'Rechnungen ansehen', en: 'View invoices' },
  'cmd.c.fristen': { de: 'Fristen ansehen', en: 'View Fristen' },
  'cmd.c.meldungen': { de: 'Meldungen ansehen', en: 'View Meldungen' },
  'cmd.c.auswertungen': { de: 'Auswertungen öffnen', en: 'Open the reports' },
  'cmd.c.verlauf': { de: 'Verlauf ansehen', en: 'View Verlauf' },

  // Zu erledigen: one compact row per item, Rückfragen first
  'erl.titel': { de: 'Wartet auf dich', en: 'Waiting for you' },
  'erl.titel.tip': { de: 'Das Dringendste steht oben: erst Rückfragen, dann Regeln, dann Vorschläge, dann Neues.', en: 'Most urgent first: Rückfragen, then Regeln, then Vorschläge, then new items.' },
  'term.rueckfrage': { de: 'Rückfrage', en: 'Rückfrage' },
  'term.rueckfrage.tip': { de: 'Eine Frage, die der Beleg nicht selbst beantwortet. Du antwortest einmal, danach läuft es weiter.', en: 'A question the Beleg cannot answer by itself. You answer once, then it carries on.' },
  'term.vorschlag': { de: 'Vorschlag', en: 'Vorschlag' },
  'term.vorschlag.tip': { de: 'Decuma hat die Buchung vorbereitet. Sie gilt erst, wenn du sie buchst.', en: 'Decuma has prepared the Buchung. It only counts once you book it.' },
  'term.regel': { de: 'Regel', en: 'Regel' },
  'term.regel.tip': { de: 'Eine Regel möchte etwas tun, das die Freigaberichtlinie nicht allein erlaubt. Du entscheidest.', en: 'A Regel wants to do something the Freigaberichtlinie does not allow on its own. You decide.' },
  'erl.n_mal': { de: '{n} Mal', en: '{n} times' },
  'erl.alle_annehmen': { de: 'Alle {n} ausführen', en: 'Run all {n}' },
  'erl.alle_ablehnen': { de: 'Alle {n} ablehnen', en: 'Decline all {n}' },
  'erl.lade': { de: 'Wird geladen', en: 'Loading' },

  // Scannen
  'scan.art': { de: 'Was ist es?', en: 'What is it?' },
  'scan.art.beleg': { de: 'Beleg', en: 'Beleg' },
  'scan.art.rechnung': { de: 'Rechnung an einen Kunden', en: 'Invoice to a customer' },
  'scan.mail': { de: 'Aus E-Mail weiterleiten', en: 'Forward from e-mail' },
  'scan.mail.zeile': { de: 'Leite Rechnungen an diese Adresse weiter. Jeder Anhang kommt als Beleg im Eingang an.', en: 'Forward invoices to this address. Every attachment arrives as a Beleg in the Inbox.' },
  'scan.mail.ohne': { de: 'Du hast noch keine Adresse zum Weiterleiten.', en: 'You have no address to forward to yet.' },
  'scan.mail.einrichten': { de: 'Adresse einrichten', en: 'Set up an address' },

  // notification centre
  'nt.oeffnen': { de: 'Öffnen', en: 'Open' },

  // Verlauf
  'log.begruendung.spalte': { de: 'Begründung', en: 'Begründung' },
  'log.ohne_system': { de: 'Ohne die Einträge des Systems. Wähle „System“ im Filter „Wer“, um sie zu sehen.', en: 'Without the entries of the system. Choose "System" in the filter "Who" to see them.' },
  'log.tip': { de: 'Wer was getan hat und warum: du, eine Regel, ein API-Schlüssel, der Agent oder ein Berater.', en: 'Who did what and why: you, a Regel, an API-Schlüssel, the Agent or a Berater.' },


  // Mehr (phone)
  'mehr.du_arbeitest': { de: 'Du arbeitest für', en: 'You work for' },
  'mehr.blick': { de: 'Auf einen Blick', en: 'At a glance' },

  // Konto > Du
  'du.daten_link': { de: 'Deine Daten exportieren', en: 'Export your data' },
  'du.loeschen': { de: 'Account löschen', en: 'Delete the Account' },
  'du.loeschen.text': { de: 'Mit dem Account löschst du alles, wovon du Inhaber bist, und deine Zugriffe enden.', en: 'Deleting the Account deletes everything you are the Inhaber of, and your access ends.' },
  'du.loeschen.export': { de: 'Willst du die Daten behalten, exportiere sie vorher:', en: 'To keep the data, export it first:' },
  'du.loeschen.keine': { de: 'Zu deinem Account gehört kein {m} mehr.', en: 'No {m} belongs to your Account any more.' },
} satisfies Record<string, { de: string; en: string; quelle?: string }>
