// Texts of the shell area (prototype alignment): command field of the Startseite, Zu erledigen,
// Scannen, notification centre, Verlauf, Suche, Mehr. Same shape as strings.ts.
export const SHELL = {
  // Startseite: top line, greeting, composer, task cards
  'start.gruss.morgen': { de: 'Guten Morgen, {name}', en: 'Good morning, {name}' },
  'start.gruss.tag': { de: 'Guten Tag, {name}', en: 'Good afternoon, {name}' },
  'start.gruss.abend': { de: 'Guten Abend, {name}', en: 'Good evening, {name}' },
  'start.frist': { de: 'Nächste Steuerfrist', en: 'Next tax Frist' },
  'start.frist.ueberfaellig': { de: 'Überfällige Steuerfrist', en: 'Overdue tax Frist' },
  'start.plus': { de: 'Weitere Tools', en: 'More tools' },
  'start.q.rechnung': { de: 'Neue Rechnung', en: 'New invoice' },
  'start.q.hochladen': { de: 'Beleg hochladen', en: 'Upload Beleg' },
  'start.q.zuordnen': { de: 'Belege zuordnen', en: 'Match Belege' },
  'start.m.import': { de: 'Kontoauszug importieren', en: 'Import a bank statement' },
  'start.m.meldungen': { de: 'Meldungen', en: 'Filings' },
  'start.m.fristen': { de: 'Fristen', en: 'Fristen' },
  'start.m.suche': { de: 'Suche', en: 'Search' },
  'start.karten': { de: 'Aufgaben', en: 'Tasks' },
  'start.k.bank': { de: 'Bank verbinden', en: 'Connect your bank' },
  'start.k.firma': { de: 'Unternehmensdaten vervollständigen', en: 'Complete your company details' },
  'start.k.rechnung': { de: 'Erste Rechnung schreiben', en: 'Write your first invoice' },
  'start.k.belege': { de: 'Belege zuordnen', en: 'Match Belege' },
  'start.k.umsaetze': { de: 'Umsätze abgleichen', en: 'Reconcile transactions' },
  'start.k.bis': { de: 'bis {date}', en: 'by {date}' },
  'start.k.offen': { de: '{n} offen', en: '{n} open' },
  'start.k.offen.sr': { de: 'Offen', en: 'Open' },
  'start.k.erledigt': { de: 'Erledigt', en: 'Done' },
  'start.tab.erledigen.tip': { de: 'Das Dringendste steht oben: erst Rückfragen, dann Vorschläge, dann Neues.', en: 'Most urgent first: Rückfragen, then Vorschläge, then new items.' },
  'start.laedt': { de: 'Wird geladen', en: 'Loading' },
  'start.fristen.ueberfaellig': { de: '{n} überfällige Fristen', en: '{n} overdue Fristen' },

  // the one field of the Startseite
  'cmd.label': { de: 'Eingabe', en: 'Input' },
  'cmd.ph': { de: 'Suchen, Befehl eingeben oder Beleg hierher ziehen', en: 'Search, type a command or drop a Beleg here' },
  'cmd.ph.m': { de: 'Suchen oder Befehl', en: 'Search or command' },
  'cmd.suchen': { de: 'Suchen', en: 'Search' },
  'cmd.alle': { de: 'Alle Treffer für „{q}“ ansehen', en: 'View all results for "{q}"' },
  'cmd.ablegen': { de: 'Loslassen, dann wählst du im Scannen, was damit geschieht.', en: 'Release to continue in Scan.' },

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
