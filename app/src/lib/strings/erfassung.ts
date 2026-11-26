// Texts of the capture round (reading again, the proposed Kategorie). Same shape as strings.ts.
export const ERFASSUNG = {
  'lesen.erneut': { de: 'Erneut lesen', en: 'Read again' },
  'lesen.fehlgeschlagen': { de: 'Der Beleg konnte gerade nicht gelesen werden. Lies ihn erneut oder erfasse seine Daten.', en: 'The Beleg could not be read just now. Read it again or enter its data.' },
  'lesen.ungelesen': { de: 'Der Beleg ist noch nicht gelesen. Lies ihn erneut oder erfasse seine Daten.', en: 'The Beleg is not read yet. Read it again or enter its data.' },
  'lesen.erneut.ok': { de: 'Beleg gelesen.', en: 'Beleg read.' },
  'lesen.erneut.nichts': { de: 'Der Beleg konnte wieder nicht gelesen werden.', en: 'The Beleg could not be read again.' },
} satisfies Record<string, { de: string; en: string; quelle?: string }>
