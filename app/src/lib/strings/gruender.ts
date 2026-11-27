// Texts of the founder guide (#206, #208): Gewerbe or freier Beruf at the start, Kirchensteuer in the
// payment plan. German and English.
type Entry = { de: string; en: string; quelle?: string }

export const GRUENDER = {
  'ob.taetigkeit.was': { de: 'Was machst du genau?', en: 'What exactly do you do?' },
  'ob.taetigkeit.was.tip': { de: 'Zum Beispiel „Übersetzung“ oder „Onlinehandel“. Decuma zeigt, was die amtlichen Hinweise dazu sagen; die Antwort gibst du.', en: 'For example "Übersetzung" or "Onlinehandel". Decuma shows what the official guidance says about it; you give the answer.' },
  'ob.taetigkeit.quellen': { de: 'Was die amtlichen Hinweise dazu sagen', en: 'What the official guidance says' },
  'ob.taetigkeit.folgen': { de: 'Was daraus folgt', en: 'What follows' },
  'ob.taetigkeit.finanzamt': { de: 'Vorschlag Finanzamt: {fa}', en: 'Suggested Finanzamt: {fa}' },
  'vw.zahl.kist': { de: 'darin Kirchensteuer {b}', en: 'including Kirchensteuer {b}' },
} satisfies Record<string, Entry>
