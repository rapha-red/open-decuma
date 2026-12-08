<script lang="ts">
  // The Vorgang sheet, also the Beleg detail: the document (pages, zoom, original), the Belegdaten
  // as fields ("gelesen", "bitte prüfen", "korrigiert" with who, when and the earlier value), the
  // Vorschlag as a sentence, the Rückfrage with its typed answers, and "Nächster Schritt" per state.
  // A Mandant without a Betrieb sees the Beleg and its original only.
  import Glosse from '../lib/Glosse.svelte'
  import { command, query, hochladen, type Warnung, type Schemas } from '../lib/api'
  import { app, inhaber, privat, zaehlen } from '../lib/app.svelte'
  import { t, datum, lang } from '../lib/i18n.svelte'
  import { go, href } from '../lib/router.svelte'
  import { toast } from '../lib/toast.svelte'
  import { tip } from '../lib/tip'
  import { kategorien, cent, eingabe, typedNumber, fragtErhalten, fragtVorab, tagVorschlag, zahlungFolgt, fragtSteuerfrei, fragtAnteil, geld, dorthin, type Bezahlt, type Beleg, type Belegdaten, type Feld, type Kategorie, type Vorgang } from '../lib/buch'
  import { zeitraumName } from '../lib/lohn'
  import { vonWem } from '../lib/wer'
  import type { Key } from '../lib/strings'
  import Sheet from '../lib/Sheet.svelte'
  import Dokument from '../lib/Dokument.svelte'
  import Naechster from '../lib/Naechster.svelte'
  import Confirm from '../lib/Confirm.svelte'
  import NichtRelevant from '../lib/NichtRelevant.svelte'
  import Eingangstag from '../lib/Eingangstag.svelte'
  import Refusal from '../lib/Refusal.svelte'
  import WieBezahlt from '../lib/WieBezahlt.svelte'
  import Warnungen from '../lib/Warnungen.svelte'
  import Lieferart from '../lib/Lieferart.svelte'
  import Zeilen, { frageOffen, leereZeile, mitVorschlag, mitVorsteuer, weitereAngaben, wirksam, zeileEingabe, zeilenAus, type Zeile } from '../lib/Zeilen.svelte'
  import { heute } from '../lib/mandant'

  let { vorgangId, belegId, close, trail }: { vorgangId?: string; belegId?: string; close: string; trail: [string, string][] } = $props()

  let v = $state<Vorgang | null>(null)
  let beleg = $state<Beleg | null>(null)
  let andere = $state<Beleg | null>(null)
  let liste = $state<Kategorie[]>([])
  let error = $state<unknown>(null)
  let warnungen = $state<Warnung[]>([])
  let busy = $state(false)

  async function laden() {
    try {
      if (vorgangId) {
        v = await query('case.get', { case_id: vorgangId })
        beleg = v.belege[0] ?? null
      } else if (belegId) {
        beleg = await query('beleg.get', { beleg_id: belegId })
        v = beleg.case_id && !privat() ? await query('case.get', { case_id: beleg.case_id }) : null
      }
      const r = v?.questions.find((x) => x.state === 'offen' && x.andere_beleg_id)
      andere = r ? await query('beleg.get', { beleg_id: r.andere_beleg_id! }) : null
      fuellen()
    } catch (e) {
      error = e
    }
  }
  laden()

  // The form of the Belegdaten: the current record, as fields.
  const f = $state({ aussteller: '', belegdatum: '', leistungsdatum: '', erhalten: '', rechnungsnummer: '', bezahlt: 'noch_offen' as Bezahlt, begruendung: '' })
  let zeilen = $state<Zeile[]>([])
  const bestaetigt = $state<Record<string, boolean>>({})
  let korrigieren = $state(false)
  const bd = $derived(beleg?.belegdaten ?? null)
  const fe = $derived((bd?.felder ?? {}) as Record<string, Feld<string> | undefined>)
  const text = (x: Feld<unknown> | null | undefined) => (x?.wert == null ? '' : String(x.wert))
  /** An amount of the Beleg in its currency (a foreign one as read, else euros). */
  const inWaehrung = (c: number | null) => (text(fe.waehrung) && text(fe.waehrung) !== 'EUR' ? geld(c).replace('€', text(fe.waehrung)) : geld(c))

  function fuellen() {
    vorab = rechnungZu = anteil = undefined
    const fd = beleg?.belegdaten?.felder
    f.aussteller = text(fd?.aussteller)
    f.belegdatum = text(fd?.belegdatum)
    f.leistungsdatum = text(fd?.leistungsdatum)
    ganzerMonat = fd?.whole_month?.wert === true
    f.rechnungsnummer = text(fd?.rechnungsnummer)
    f.erhalten = v?.proposal?.erfassung.belegdaten.rechnung_erhalten_am ?? ''
    f.bezahlt = (v?.proposal?.erfassung.paid as Bezahlt) ?? 'noch_offen'
    // The Kategorie the decision proposed stands preselected where the reading named none; a booked
    // Vorgang shows its recorded lines (an amount of the proposal would hide a correction, #50).
    zeilen = v?.state === 'gebucht' ? zeilenAus(fd) : mitVorschlag(zeilenAus(fd), v?.proposal?.erfassung.belegdaten.rows)
    // Nothing read yet: the sheet itself takes the amounts and books (the fuller form is "Erfassen").
    // The Belegdatum stays empty: today would be a guess that looks like a reading.
    if (v?.state === 'neu' && beleg && !fd && !privat() && !zeilen.length) zeilen = [leereZeile()]
    kategorien(f.belegdatum || undefined).then((k) => (liste = k), () => {})
  }

  const gebucht = $derived(v?.state === 'gebucht')

  // "Immer so behandeln": after a person booked it, the Kontierungsregel this Vorgang suggests; a
  // Regel that booked it is named with its link.
  const von = $derived((v?.posted_by ?? null) as { kind: string; id?: string } | null)
  let durchRegel = $state<{ id: string; name: string } | null>(null)
  let vorschlagRegel = $state<{ rule: Schemas['RegelDaten']; satz: string } | null>(null)
  let regelNeu = $state<string | null>(null)
  const weg = (id: string) => `decuma.immer_so.${id}`
  $effect(() => {
    durchRegel = null
    vorschlagRegel = null
    if (!gebucht || !v || privat()) return
    const vid = v.case_id
    if (von?.kind === 'regel' && von.id) {
      const rid = von.id
      query('rule.get', { rule_id: rid }).then((r) => (durchRegel = { id: rid, name: r.name }), () => (durchRegel = { id: rid, name: '' }))
    } else if (von?.kind === 'human') {
      let aus = false
      try {
        aus = localStorage.getItem(weg(vid)) === '1'
      } catch {
        /* shown */
      }
      if (!aus) query('rule.draft_from_case', { case_id: vid }).then((x) => (vorschlagRegel = x), () => {})
    }
  })
  function nurDiesesMal() {
    try {
      localStorage.setItem(weg(v!.case_id), '1')
    } catch {
      /* for this page only */
    }
    vorschlagRegel = null
  }
  const immerSo = () =>
    tun(async () => {
      const regel = vorschlagRegel!.rule
      const probe = await query('rule.test', { rule: regel })
      const r = await command('rule.create', { rule: regel })
      await command('rule.activate', { rule_id: r.rule_id, pruefsumme: probe.pruefsumme })
      regelNeu = r.rule_id
      nurDiesesMal()
      toast(t('regel.immer_so.ok'))
    })
  const offen = $derived(v?.questions.find((r) => r.state === 'offen') ?? null)
  const vorsteuer = $derived(mitVorsteuer(zeilen, liste))
  const bearbeitbar = $derived(!!v && !privat() && (!gebucht || korrigieren) && v.state !== 'erledigt_ohne_buchung')
  // Fields to look at: "bitte prüfen" and not yet confirmed or changed.
  const KOPF = ['aussteller', 'belegdatum', 'leistungsdatum', 'rechnungsnummer'] as const
  const pruefen = $derived(KOPF.filter((k) => fe[k]?.zustand === 'bitte_pruefen' && !bestaetigt[k] && f[k] === text(fe[k])))
  const zeilenPruefen = $derived((bd?.felder.zeilen ?? []).some((z) => Object.values(z).some((x) => (x as Feld<unknown> | undefined)?.zustand === 'bitte_pruefen')) && !bestaetigt.zeilen)

  /** The record before the current one, for "korrigiert" and the earlier value. */
  const vorher = $derived<Belegdaten | null>(bd?.replaced ? (beleg?.history.find((x) => x.id === bd.replaced) ?? null) : null)
  function korrigiert(k: string): string | null {
    if (!vorher || !bd) return null
    const alt = text((vorher.felder as Record<string, Feld<unknown> | undefined>)[k])
    return alt !== text(fe[k]) ? alt || '–' : null
  }
  // What this record changed in the lines against the one before, by effective value (#50): the gross
  // amount and the rate, or where both stay, the split into net and tax. A Kategorie added or the net
  // entered instead of the gross is no change.
  const zeilenGeaendert = $derived.by(() => {
    if (!vorher || !bd) return ''
    const [a, b] = [zeilenAus(vorher.felder), zeilenAus(bd.felder)]
    const satz = (s: string | undefined) => (s ? `${s} %` : '–')
    const betrag = (c: number | null | undefined) => (c == null ? '–' : inWaehrung(c))
    const teile: string[] = []
    for (let i = 0; i < Math.max(a.length, b.length); i++) {
      const [x, y] = [a[i] && wirksam(a[i], liste), b[i] && wirksam(b[i], liste)]
      const w: string[] = []
      const feld = (k: 'brutto' | 'netto' | 'steuer', name: Key) => x?.[k] !== y?.[k] && w.push(t('mark.wert', { feld: t(name), alt: betrag(x?.[k]), neu: betrag(y?.[k]) }))
      feld('brutto', 'beleg.feld.brutto')
      if (x?.satz !== y?.satz) w.push(t('mark.wert', { feld: t('beleg.feld.steuersatz'), alt: satz(x?.satz), neu: satz(y?.satz) }))
      if (!w.length) (feld('netto', 'beleg.feld.netto'), feld('steuer', 'beleg.feld.steuer'))
      if (w.length) teile.push((Math.max(a.length, b.length) > 1 ? t('mark.zeile', { n: i + 1 }) : '') + w.join(', '))
    }
    return teile.join('; ')
  })

  function eingabeDaten() {
    return {
      ...weitereAngaben(bd?.felder),
      issuer: f.aussteller.trim() || undefined,
      belegdatum: f.belegdatum || undefined,
      leistungsdatum: f.leistungsdatum || undefined,
      whole_month: (monatOffen && ganzerMonat) || undefined,
      rechnungsnummer: f.rechnungsnummer.trim() || undefined,
      // The currency as read: a foreign amount is converted at the official monthly rate.
      currency: text(fe.waehrung) || undefined,
      // The day of receipt only where a line carries Vorsteuer (a line without it asks none).
      rechnung_erhalten_am: (vorsteuer && f.erhalten) || undefined,
      rows: zeilen.map(zeileEingabe),
    }
  }

  // The Beleg names only the month of the supply (or a whole month that does not say which): the person
  // can say that the supply covers all of it; another day than the last one says the opposite.
  let ganzerMonat = $state(false)
  // Ticking it sets the last day; another day typed clears it (the server refuses the two together).
  $effect(() => {
    if (f.leistungsdatum && f.leistungsdatum !== text(fe.supply_to)) ganzerMonat = false
  })
  const monatOffen = $derived.by(() => {
    const [von, bis] = [text(fe.supply_from), text(fe.supply_to)]
    if (!von.endsWith('-01') || text(fe.supply_precision) === 'days') return false
    const [j, m] = von.split('-').map(Number)
    return bis === new Date(Date.UTC(j, m, 0)).toISOString().slice(0, 10)
  })

  // Paid before a supply in a later month: the period the person chose, asked by the refusal.
  let vorab = $state<'payment' | 'supply' | undefined>(undefined)
  // The invoice of an expense booked before it: its case, or null for an expense of its own.
  let rechnungZu = $state<string | null | undefined>(undefined)
  let anteil = $state<'full' | 'partial' | 'none' | undefined>(undefined)
  const steuerfrei = () => command('master_data.set_from', { valid_from: `${(f.leistungsdatum || heute()).slice(0, 4)}-01-01`, exempt_turnover: true }).then(() => toast(t('steuerfrei.gespeichert')), (x) => (error = x))

  async function tun(fn: () => Promise<unknown>) {
    busy = true
    error = null
    try {
      await fn()
    } catch (e) {
      error = e
    } finally {
      busy = false
    }
  }

  /** "Rückgängig" after a Buchung: a Storno; the Vorgang returns to its state before. */
  const rueckgaengig = (buchungId: string) => async () => {
    try {
      await command('buchung.storno', { buchung_id: buchungId }, { begruendung: t('rueckgaengig.begruendung') })
      toast(t('toast.rueckgaengig.ok'))
    } catch (e) {
      error = e
    }
    zaehlen()
    await laden()
  }

  /** A line read twice, answered "the same payment": retired with the person's reason, kept as evidence (#44). */
  let stillGrund = $state(t('stilllegen.grund_vorschlag'))
  const stilllegen = () =>
    tun(async () => {
      await command('bank_transaction.retire_duplicate', { bank_transaction_id: v!.bank_transaction_id!, original_id: v!.duplicate_of!, reason: stillGrund.trim() })
      toast(t('stilllegen.ok'))
      zaehlen()
      await laden()
    })

  /** An unread Beleg (its reading failed or found nothing) is read again through the port. */
  const erneutLesen = () =>
    tun(async () => {
      const r = await command('beleg.read_again', { beleg_id: beleg!.beleg_id })
      warnungen = r.warnings ?? []
      toast(t(r.belegdaten ? 'lesen.erneut.ok' : 'lesen.erneut.nichts'))
      zaehlen()
      await laden()
    })

  const buchen = () =>
    tun(async () => {
      const r = await command('buchung.record', { case_id: rechnungZu ?? v!.case_id, not_paid_before: rechnungZu === null || undefined, beleg_id: beleg?.beleg_id, belegdaten: eingabeDaten(), paid: f.bezahlt, prepaid_period: vorab, input_tax_share: anteil })
      warnungen = r.warnings ?? []
      if (r.buchung_id) toast(t('toast.gebucht'), rueckgaengig(r.buchung_id))
      else toast(t('toast.rueckfrage'))
      zaehlen()
      await laden()
    })

  // The Rückfragen about the Kleinunternehmer limit take a reason; the one of a Bankumsatz
  // without Beleg is answered in its Abgleich (`bank_transaction.clarify`).
  let grund = $state('')
  /** The typed answer of a reading_question with free_text. */
  let frei = $state('')
  const mitGrund = $derived(!!offen?.kind.startsWith('kleinunternehmer_'))
  const umsatz = $derived(offen?.kind === 'bankumsatz_ohne_beleg' ? (v?.bank_transaction_id ?? null) : null)
  // "Der Beleg folgt" needs no further data: answered right here; the rest is the Abgleich.
  const folgt = () =>
    tun(async () => {
      await command('bank_transaction.clarify', { bank_transaction_id: umsatz!, answer: 'beleg_folgt' })
      toast(t('toast.beantwortet'))
      zaehlen()
      await laden()
    })
  // An import without balances: per held-back line new payment or read already; or the closing
  // balance of the statement.
  let wahl = $state<Record<number, boolean>>({})
  let tage = $state<Record<number, string>>({})
  const entscheiden = () =>
    tun(async () => {
      await command('bank_transaction.decide_held_back', { question_id: offen!.question_id, rows: (offen!.rows ?? []).map((z) => ({ nr: z.nr, uebernehmen: wahl[z.nr] })) })
      zaehlen()
      await laden()
    })
  let anfangsdatum = $state('')
  const anfangDatieren = () =>
    tun(async () => {
      await command('bank_import.set_start_date', { question_id: offen!.question_id, date: anfangsdatum })
      zaehlen()
      await laden()
    })
  const datieren = () =>
    tun(async () => {
      await command('bank_transaction.set_posting_date', { question_id: offen!.question_id, rows: (offen!.rows ?? []).map((z) => ({ nr: z.nr, posting_date: tage[z.nr] })) })
      zaehlen()
      await laden()
    })
  // A question whose answers are choices (reading questions, the Kategorie per line): one answer,
  // the inputs it takes prefilled with their proposal; the warning stays visible beside it.
  // The corrected invoice, filed as a Beleg of its own.
  let berichtigt = $state<FileList | null>(null)
  async function berichtigterBeleg() {
    if (!berichtigt?.length) return undefined
    const { hash } = await hochladen(berichtigt[0])
    return (await command('beleg.deliver', { pages: [hash], channel: 'app' })).beleg_id
  }
  let gewaehlt = $state('')
  let eingaben = $state<Record<string, string>>({})
  let fuerFrage = ''
  $effect(() => {
    if (!offen || offen.question_id === fuerFrage) return
    fuerFrage = offen.question_id
    gewaehlt = offen.choices?.length === 1 ? offen.choices[0].code : ''
    eingaben = Object.fromEntries((offen.choices ?? []).flatMap((c) => c.inputs ?? []).map((i) => [i.field, i.proposal ?? '']))
  })
  const wahl_ = $derived(offen?.choices?.find((c) => c.code === gewaehlt) ?? null)
  const waehlen = () =>
    tun(async () => {
      if (wahl_?.inputs?.some((i) => i.field === 'corrected_beleg_id')) eingaben.corrected_beleg_id = (await berichtigterBeleg())!
      const inputs = (wahl_?.inputs ?? []).map((i) => ({ field: i.field, value: (eingaben[i.field] ?? '').trim() }))
      const r = await command('question.answer', { question_id: offen!.question_id, answer: gewaehlt, inputs: inputs.length ? inputs : undefined })
      zaehlen()
      if (r.buchung_id) toast(t('toast.gebucht'), rueckgaengig(r.buchung_id))
      else toast(t('toast.beantwortet'))
      await laden()
    })
  /** The label of an input: the line of a Kategorie, else the field's name. */
  const eingabeName = (field: string) => {
    const z = /^zeilen\.(\d+)\.kategorie$/.exec(field)
    return z ? t('wahl.zeile', { n: Number(z[1]) + 1 }) : t(`wahl.feld.${field}` as Key)
  }
  const antworten = (code: string) =>
    tun(async () => {
      const r = await command('question.answer', { question_id: offen!.question_id, answer: code }, { begruendung: grund.trim() || undefined })
      zaehlen()
      if (r.buchung_id) toast(t('toast.gebucht'), rueckgaengig(r.buchung_id))
      await laden()
    })

  // fixkosten_betrag_weicht_ab: three answers; "Nachtrag liegt vor" takes the Nachtrag with its amounts.
  let mitNachtrag = $state(false)
  let nachtragDatei = $state<FileList | null>(null)
  const nt = $state({ belegdatum: '', netto: '', steuer: '', steuersatz: '19' })
  const dez = (s: string) => (s.trim() ? typedNumber(s) : undefined)
  const abweichung = (antwort: string) =>
    tun(async () => {
      let nachtrag
      if (antwort === 'nachtrag') {
        const { hash } = await hochladen(nachtragDatei![0])
        const b = await command('beleg.deliver', { pages: [hash], channel: 'app' })
        const netto = dez(nt.netto)
        const steuer = dez(nt.steuer)
        nachtrag = { beleg_id: b.beleg_id, belegdatum: nt.belegdatum, netto, steuer, steuersatz: netto ? dez(nt.steuersatz) : undefined }
      }
      const r = await command('recurring_expense.clarify_deviation', { question_id: offen!.question_id, answer: antwort, nachtrag })
      zaehlen()
      if ((r as { buchung_id?: string }).buchung_id) toast(t('toast.gebucht'), rueckgaengig((r as { buchung_id: string }).buchung_id))
      await laden()
    })

  // kurs_fehlt: the official monthly rate as the publication states it, with its source.
  const kurs = $state({ kurs: '', am: '', fundstelle: '' })
  const kursEintragen = (e: SubmitEvent) => (
    e.preventDefault(),
    tun(async () => {
      const r = await command('exchange_rate.record', { currency: offen!.currency!, month: offen!.month!, exchange_rate: typedNumber(kurs.kurs), veroeffentlicht_am: kurs.am, fundstelle: kurs.fundstelle.trim(), question_id: offen!.question_id })
      zaehlen()
      if (r.buchung_id) toast(t('fxq.done'), rueckgaengig(r.buchung_id))
      await laden()
    })
  )

  let korrekturFrage = $state(false)
  const speichern = (buchenAuch = false) =>
    tun(async () => {
      // A field left out keeps its recorded value: one the person emptied is named.
      const daten = { ...eingabeDaten(), recipient_ust_idnr: text(fe.recipient_ust_idnr) || undefined }
      const leer = ([['aussteller', 'issuer'], ['belegdatum', 'belegdatum'], ['leistungsdatum', 'leistungsdatum'], ['rechnungsnummer', 'rechnungsnummer']] as const).filter(([k, p]) => text(fe[k]) && !daten[p]).map(([, p]) => p)
      const clear = [...leer, ...(!daten.rows.length && bd?.felder.zeilen?.length ? (['rows'] as const) : [])]
      const r = await command('beleg_data.correct', { beleg_id: beleg!.beleg_id, belegdaten: daten, clear, korrektur_buchen: buchenAuch || undefined }, { begruendung: f.begruendung.trim() || undefined })
      warnungen = r.warnings ?? []
      toast(t(r.buchung_id ? 'toast.korrektur_gebucht' : 'toast.korrektur'))
      korrigieren = false
      f.begruendung = ''
      zaehlen()
      await laden()
    })

  let erledigenFrage = $state(false)

  // Waiting for the corrected invoice: its receipt books the Vorsteuer (incoming_invoice.receive_amendment).
  let zugang = $state(heute())
  // What the corrected invoice adds or changes; empty fields keep the captured value.
  const ANGABEN = ['aussteller_anschrift', 'aussteller_steuernummer', 'empfaenger', 'empfaenger_anschrift', 'leistung'] as const
  const angaben = $state<Record<(typeof ANGABEN)[number], string>>({ aussteller_anschrift: '', aussteller_steuernummer: '', empfaenger: '', empfaenger_anschrift: '', leistung: '' })
  const berichtigungErhalten = () =>
    tun(async () => {
      const belegdaten = Object.fromEntries(ANGABEN.filter((k) => angaben[k].trim()).map((k) => [k, angaben[k].trim()]))
      const r = await command('incoming_invoice.receive_amendment', { beleg_id: beleg!.beleg_id, zugang, berichtigung_beleg_id: await berichtigterBeleg(), belegdaten: Object.keys(belegdaten).length ? belegdaten : undefined })
      warnungen = r.warnings ?? []
      toast([t('er.berichtigung.ok', { zeitraum: zeitraumName(r.period ?? '') }), r.next_step ?? ''].join(' ').trim())
      zaehlen()
      await laden()
    })

  // Named by what it is about (Aussteller, payer or payee), else by its Beleg number.
  const titel = $derived(v?.title || f.aussteller || (beleg ? t('beleg.nummer', { n: beleg.number }) : t('vorgang.titel')))
  const betrag = $derived(v?.amount ?? bd?.felder.brutto?.wert ?? null)
  const dot = $derived(v?.state === 'rueckfrage' ? 'attn' : v?.state === 'gelesen' || v?.state === 'vorgeschlagen' ? 'an' : '')
  /** Nothing was read from the Beleg: the amounts are typed here, the other fields are optional. */
  const leer = $derived(v?.state === 'neu' && !bd)
  // A Vorgang a Rückfrage closed is "Rückfrage beantwortet", not "Ohne Buchung erledigt".
  const nachRueckfrage = $derived(v?.state === 'erledigt_ohne_buchung' && v.done?.reason === 'rueckfrage_beantwortet')
  const zustand = $derived(v ? (nachRueckfrage ? t('grund.rueckfrage_beantwortet') : t(`zustand.${v.state}` as Key)) : '')
  const beantwortet = $derived(v?.questions.filter((r) => r.state === 'beantwortet') ?? [])
  /** The answer as the person chose it. */
  const antwortText = (r: Vorgang['questions'][number]) => r.antworten.find((a) => a.code === r.answer)?.text ?? (r.free_text ? (r.answer ?? '') : r.answer === 'datiert' ? t('vorgang.antwort.datiert') : r.answer === 'kurs_erfasst' ? t('vorgang.antwort.kurs') : r.answer === 'entschieden' ? t('vorgang.antwort.entschieden') : '')
</script>

  {#snippet kopfFelder(keys: readonly (typeof KOPF)[number][])}
          {#each keys as k (k)}
            {@const alt = korrigiert(k)}
            {@const o = bd?.origin?.[k]}
            <div class="feldzeile">
              <label class="field" for={`vg-${k}`}>
                <span>
                  {t(`beleg.feld.${k}` as Key)}
                  {#if alt !== null}<span class="mark">{t('mark.korrigiert', { wer: vonWem(bd!.recorded_by), datum: datum(bd!.recorded_at, true) })}</span>
                  {:else if fe[k]}<span class="mark" class:attn={pruefen.includes(k)}>{bestaetigt[k] ? t('mark.von_dir') : (o?.source ?? bd?.quelle) === 'person' ? t('mark.eingetragen', { wer: vonWem(o?.entered_by ?? bd!.recorded_by) }) : t(`mark.${fe[k]!.zustand}` as Key)}</span>{/if}
                </span>
                <input id={`vg-${k}`} type={k.endsWith('datum') ? 'date' : 'text'} bind:value={f[k]} readonly={!bearbeitbar} />
              </label>
              {#if pruefen.includes(k) && bearbeitbar}<button type="button" class="btn" onclick={() => (bestaetigt[k] = true)}>{t('karte.stimmt')}<span class="sr"> {t(`beleg.feld.${k}` as Key)}</span></button>{/if}
              {#if alt !== null}<p class="quiet">{t('mark.vorher', { wert: alt })}</p>{/if}
            </div>
          {/each}
  {/snippet}

<Sheet title={titel} sub={[beleg ? t('vorgang.eingang', { datum: datum(beleg.eingang_am) }) : '', v && (v.created_by as { kind?: string } | null)?.kind !== 'human' ? t('vorgang.angelegt_durch', { wer: vonWem(v.created_by) }) : ''].filter(Boolean).join(' · ')} {close} {trail} wide>
  <Refusal {error} />
  <div class="vorgang" class:ohne-beleg={!beleg && !andere}>
    <div>
      {#if beleg}<Dokument seiten={beleg.pages} name={`beleg-${beleg.number}`} />{/if}
      {#if beleg?.eigenbeleg}
        {@const eb = beleg.eigenbeleg as { nummer: string; empfaenger: string; zweck: string; begruendung: string }}
        <dl class="facts eigen">
          <div class="fact"><dt><Glosse text={t('eigenbeleg.titel')} /></dt><dd>{eb.nummer}</dd></div>
          <div class="fact"><dt>{t('eigenbeleg.empfaenger')}</dt><dd>{eb.empfaenger}</dd></div>
          <div class="fact"><dt>{t('eigenbeleg.zweck')}</dt><dd>{eb.zweck}</dd></div>
          <div class="fact"><dt>{t('eigenbeleg.begruendung')}</dt><dd>{eb.begruendung}</dd></div>
        </dl>
      {/if}
      {#if andere}
        <h3>{t('vorgang.anderer_beleg', { n: andere.number })}</h3>
        <Dokument seiten={andere.pages} name={`beleg-${andere.number}`} />
      {/if}
    </div>

    <div>
      {#if v}
        <p class="kopf"><span class="status {dot}"><Glosse text={zustand} /></span>{#if betrag !== null}<span class="hero-betrag" data-testid="vorgang-betrag">{geld(betrag)}</span>{/if}</p>
      {/if}
      {#if beleg?.wartet_auf_berichtigung}
        <div class="naechster attn beantwortet" role="group" aria-label={t('naechster.label')} data-testid="wartet">
          <p><span class="label">{t('er.wartet')}</span> {beleg.wartet_auf_berichtigung}</p>
          <p class="quiet small">{t('er.berichtigung.angaben')}</p>
          {#each ANGABEN as k (k)}<label class="field"><span>{t(`er.angabe.${k}` as Key)}</span><input bind:value={angaben[k]} placeholder={text(fe[k])} autocomplete="off" /></label>{/each}
          <span class="actions left">
            <label class="field"><span>{t('er.berichtigung.zugang')}</span><input type="date" bind:value={zugang} max={heute()} required /></label>
            <label class="field"><span>{t('wahl.feld.corrected_beleg_id')}</span><input type="file" accept="application/pdf,image/*,.xml" bind:files={berichtigt} /></label>
            <button type="button" class="btn unten" disabled={busy || !zugang} onclick={berichtigungErhalten}>{t('er.berichtigung')}</button>
          </span>
        </div>
      {/if}
      {#if v}
        {#if offen}
          <div class="naechster attn" role="group" aria-label={t('naechster.label')}>
            <p><span class="label">{t('naechster.label')}</span> {offen.question}</p>
            {#if offen.proposal}{@const vs = offen.proposal}
              <p class="quiet small" data-testid="vorschlag-grund">{t('rueckfrage.vorschlag', { was: (vs.answer === 'beleg_folgt' ? null : vs.kategorie_text) ?? offen.antworten.find((x) => x.code === vs.answer)?.text ?? vs.answer, grund: vs.reason })}</p>
            {/if}
            {#if offen.kind === 'bankumsatz_ohne_beleg'}
              {#if umsatz}
                <span class="actions left">
                  {#if offen.antworten.some((x) => x.code === 'beleg_folgt')}<button type="button" class={offen.proposal?.answer === 'beleg_folgt' ? 'btn primary' : 'btn'} disabled={busy} onclick={folgt}>{offen.antworten.find((x) => x.code === 'beleg_folgt')?.text}</button>{/if}
                  <a class="btn" href={dorthin(`/ausgaben/zahlungen/${umsatz}`)}>{t('vorgang.im_abgleich')}</a>
                </span>
              {/if}
            {:else if offen.kind === 'bankumsaetze_vorgelegt'}
              <ul class="plain" data-testid="vorgelegt">
                {#each offen.rows ?? [] as z (z.nr)}
                  <li>
                    <fieldset>
                      <legend>{datum(z.posting_date ?? '')} · {z.name ?? ''} · {z.remittance_info} · <span class="betrag">{geld(String(z.amount))}</span></legend>
                      <label class="check"><input type="radio" name={`vl-${z.nr}`} checked={wahl[z.nr] === true} onchange={() => (wahl[z.nr] = true)} /><span>{t('vorgang.vorgelegt.neu')}</span></label>
                      <label class="check"><input type="radio" name={`vl-${z.nr}`} checked={wahl[z.nr] === false} onchange={() => (wahl[z.nr] = false)} /><span>{t('vorgang.vorgelegt.doppelt')}</span></label>
                    </fieldset>
                  </li>
                {/each}
              </ul>
              <button type="button" class="btn primary" disabled={busy || (offen.rows ?? []).some((z) => wahl[z.nr] === undefined)} onclick={entscheiden}>{t('vorgang.entscheiden')}</button>
            {:else if offen.kind === 'anfangsdatum_fehlt'}
              <form class="actions left" onsubmit={(e) => (e.preventDefault(), anfangDatieren())}>
                <label class="field"><span>{t('vorgang.anfangsdatum')}</span><input type="date" bind:value={anfangsdatum} required /></label>
                <button class="btn primary" disabled={busy}>{t('vorgang.anfangsdatum.aktion')}</button>
              </form>
            {:else if offen.kind === 'buchungstag_fehlt'}
              <form onsubmit={(e) => (e.preventDefault(), datieren())}>
                <ul class="plain" data-testid="ohne-buchungstag">
                  {#each offen.rows ?? [] as z (z.nr)}
                    <li>
                      <label class="field"><span>{z.name ?? z.remittance_info} · <span class="betrag">{geld(String(z.amount))}</span> · {t('vorgang.valuta', { datum: datum(z.value_date ?? '') })}</span><input type="date" bind:value={tage[z.nr]} required /></label>
                    </li>
                  {/each}
                </ul>
                <button class="btn primary" disabled={busy}>{t('vorgang.datieren')}</button>
              </form>
            {:else if offen.kind === 'fixkosten_angabe_fehlt'}
              <a class="btn" href="#/ausgaben/wiederkehrend">{t('fx.zur_serie')}</a>
            {:else if offen.kind === 'fixkosten_betrag_weicht_ab'}
              <div class="actions left">
                <button type="button" class="btn" aria-pressed={mitNachtrag} disabled={busy} onclick={() => (mitNachtrag = !mitNachtrag)}>{t('fx.a.nachtrag')}</button>
                <button type="button" class="btn" disabled={busy} onclick={() => abweichung('einmalig')}>{t('fx.a.einmalig')}</button>
                <button type="button" class="btn" disabled={busy} onclick={() => abweichung('gehoert_nicht_dazu')}>{t('fx.a.nicht')}</button>
              </div>
              {#if mitNachtrag}
                <form class="kurs" aria-label={t('fx.a.nachtrag')} onsubmit={(e) => (e.preventDefault(), abweichung('nachtrag'))}>
                  <p class="quiet small">{t('fx.nachtrag.line')}</p>
                  <label class="field"><span>{t('fx.nachtrag.datei')}</span><input type="file" accept="application/pdf,image/*" bind:files={nachtragDatei} required /></label>
                  <div class="satz zwei">
                    <label class="field"><span>{t('fx.nachtrag.datum')}</span><input type="date" bind:value={nt.belegdatum} required /></label>
                    <label class="field"><span>{t('fx.nachtrag.netto')}</span><input inputmode="decimal" bind:value={nt.netto} /></label>
                    <label class="field"><span>{t('fx.nachtrag.steuer')}</span><input inputmode="decimal" bind:value={nt.steuer} /></label>
                    <label class="field"><span>{t('fx.nachtrag.satz')}</span><input inputmode="decimal" bind:value={nt.steuersatz} /></label>
                  </div>
                  <div class="actions left"><button class="btn primary" disabled={busy}>{t('fx.nachtrag.do')}</button></div>
                </form>
              {/if}
            {:else if offen.kind === 'kurs_fehlt'}
              <!-- R3 (D-280): no euros without the official monthly rate; the person types it with its source. -->
              <form class="kurs" onsubmit={kursEintragen}>
                <p class="quiet small">{t('fxq.line')}</p>
                <div class="satz zwei">
                  <label class="field"><span>{t('fxq.kurs', { cur: offen.currency ?? '' })}</span><input inputmode="decimal" bind:value={kurs.kurs} required /></label>
                  <label class="field"><span>{t('fxq.am')}</span><input type="date" bind:value={kurs.am} required /></label>
                </div>
                <label class="field"><span>{t('fxq.quelle')}</span><input bind:value={kurs.fundstelle} placeholder={t('fxq.quelle.ph')} required /></label>
                <div class="actions left"><button class="btn primary" disabled={busy}>{t('fxq.do')}</button></div>
              </form>
            {:else if offen.choices?.length}
              <form class="wahl" data-testid="wahl" onsubmit={(e) => (e.preventDefault(), waehlen())}>
                {#if offen.warning && !v.hints.some((h) => h.text === offen.warning)}<p class="note" data-testid="wahl-warnung">{offen.warning}</p>{/if}
                {#if offen.choices.length > 1}
                  <fieldset class="choice"><legend class="sr">{offen.question}</legend>
                    {#each offen.choices as c (c.code)}<label class="option" class:on={gewaehlt === c.code}><input type="radio" name={`wahl-${offen.question_id}`} value={c.code} bind:group={gewaehlt} required /><span>{c.text}</span></label>{/each}
                  </fieldset>
                {/if}
                {#each wahl_?.inputs ?? [] as i (i.field)}
                  <label class="field"><span>{eingabeName(i.field)}</span>
                    {#if i.input === 'date'}<input type="date" bind:value={eingaben[i.field]} required />
                    {:else if i.input === 'choice'}<select bind:value={eingaben[i.field]} required><option value="" disabled>{t('wahl.waehlen')}</option>{#each i.options ?? [] as o (o.key)}<option value={o.key}>{lang() === 'de' ? o.text_de : o.text_en}</option>{/each}</select>
                    {:else if i.field === 'corrected_beleg_id'}<input type="file" accept="application/pdf,image/*,.xml" bind:files={berichtigt} required />
                    {:else}<input bind:value={eingaben[i.field]} required autocomplete="off" />{/if}
                  </label>
                {/each}
                {#if offen.note && (wahl_?.inputs ?? []).some((i) => i.proposal)}<p class="quiet small" data-testid="wahl-hinweis">{offen.note}</p>{/if}
                <div class="actions left"><button class="btn primary" disabled={busy || !gewaehlt}>{t('wahl.antworten')}</button></div>
              </form>
            {:else}
              {#if mitGrund}<label class="field"><span>{t('feld.begruendung')}</span><textarea bind:value={grund} rows="2"></textarea></label>{/if}
              <div class="actions left">
                {#each offen.antworten as a (a.code)}{@const vor = (offen.proposal?.answer ?? offen.proposed_answer) === a.code}<button type="button" class={vor ? 'btn primary' : 'btn'} aria-pressed={vor} disabled={busy} onclick={() => antworten(a.code)}>{a.text}</button>{/each}
              </div>
              {#if offen.free_text}
                <form class="actions left" data-testid="freie-antwort" onsubmit={(e) => (e.preventDefault(), antworten(frei.trim()))}>
                  <label class="field"><span>{t('lesen.antwort')}</span><input bind:value={frei} required autocomplete="off" /></label>
                  <button class="btn primary unten" disabled={busy || !frei.trim()}>{t('lesen.antworten')}</button>
                </form>
              {/if}
            {/if}
          </div>
        {:else if beleg?.can_read_again && !privat()}
          <div class="naechster attn" role="group" aria-label={t('naechster.label')} data-testid="erneut-lesen">
            <p>{t(beleg.reading_failure === 'retryable' ? 'lesen.fehlgeschlagen' : 'lesen.ungelesen')}</p>
            <div class="actions left">
              <button type="button" class="btn primary" disabled={busy} onclick={erneutLesen}>{t('lesen.erneut')}</button>
              <a class="btn" href={href('/eingang/neu', { beleg: beleg.beleg_id, vorgang: v.case_id, von: location.hash.slice(1) })}>{t('karte.erfassen')}</a>
            </div>
          </div>
        {:else if v.next_step.code === 'retire_duplicate' && v.duplicate_of}
          <div class="naechster attn" role="group" aria-label={t('naechster.label')} data-testid="stilllegen">
            <p><span class="label">{t('naechster.label')}</span> {v.next_step.text}</p>
            {#if inhaber()}
              <form class="actions left" onsubmit={(e) => (e.preventDefault(), stilllegen())}>
                <label class="field"><span>{t('stilllegen.grund')}</span><input bind:value={stillGrund} required autocomplete="off" /></label>
                <button class="btn primary unten" disabled={busy || !stillGrund.trim()}>{t('stilllegen.aktion')}</button>
              </form>
            {:else}<p class="quiet small">{t('stilllegen.nur_inhaber')}</p>{/if}
          </div>
        {:else if v.next_step.code === 'erfassen'}
          <Naechster text={leer ? t('vorgang.neu.schritt') : v.next_step.text} action={t('karte.erfassen')} href={href('/eingang/neu', { beleg: beleg?.beleg_id, vorgang: v.case_id, von: location.hash.slice(1) })} attn />
        {:else if v.next_step.code !== 'keiner'}
          <Naechster text={v.next_step.text} attn={v.next_step.code !== 'korrigieren'} />
        {/if}

        {#if v.hints.length && !gebucht}
          <ul class="plain hinweise" aria-label={t('lesen.hinweise')} data-testid="hinweise">
            {#each v.hints as h (h.code + (h.field ?? ''))}<li class="note">{h.text}</li>{/each}
          </ul>
        {/if}

        {#if v.proposal && !gebucht}
          <p class="lead">{v.proposal.satz}</p>
          {#if v.proposal.reason}<p class="note" data-testid="vorschlag-grund">{v.proposal.reason}</p>{/if}
          {#if app.profi}
            <ul class="plain mono">{#each v.proposal.erfassung.belegdaten.rows ?? [] as z, i (i)}{@const k = liste.find((x) => x.schluessel === z.category)}<li>{k?.konto ?? ''} · {(z.steuerschluessel ?? k?.steuerschluessel[String(z.steuersatz ?? '')]) || ''} · {geld(String(z.brutto ?? z.netto ?? ''))}</li>{/each}</ul>
          {/if}
        {/if}

        {#if gebucht && durchRegel}
          <p>{t('regel.gebucht_durch')} <a href={`#/konto/automatisierung/regeln/${durchRegel.id}`}>{durchRegel.name || t('actor.regel')}</a></p>
        {/if}
        {#if vorschlagRegel}
          <div class="naechster" data-testid="immer-so">
            <p class="label">{t('regel.immer_so.frage')}</p>
            <p>{vorschlagRegel.satz}</p>
            <div class="actions left"><button type="button" class="btn primary" disabled={busy} onclick={immerSo}>{t('regel.immer_so')}</button><button type="button" class="btn" onclick={nurDiesesMal}>{t('regel.nur_dieses_mal')}</button></div>
          </div>
        {/if}
        {#if regelNeu}<p class="note" role="status">{t('regel.immer_so.ok')} <a href={`#/konto/automatisierung/regeln/${regelNeu}`}>{t('regel.zur_regel')}</a></p>{/if}
        {#if gebucht}
          <p>{t('vorgang.gebucht_von', { wer: v.posted_by ? vonWem(v.posted_by) : '', datum: datum(v.posted_at ?? '', true) })}</p>
          <ul class="plain">
            {#each v.buchungen as b (b.buchung_id)}
              <li><a href={dorthin(`/auswertungen/journal/${b.buchung_id}`)}>{t('buchung.nummer', { n: b.number })}</a>{#if b.storno_id}{' · '}{t('buchung.storniert')}{/if}</li>
            {/each}
          </ul>
        {/if}
        {#if beleg?.receipt_day && !privat()}<Eingangstag {beleg} geaendert={laden} />{/if}
        {#each beantwortet as r (r.question_id)}
          <div class="naechster beantwortet" role="group" aria-label={t('vorgang.rueckfrage')} data-testid="beantwortet">
            <p><span class="label"><Glosse text={t('vorgang.rueckfrage')} /></span> {r.question}</p>
            <p>{t('vorgang.deine_antwort', { antwort: antwortText(r) })}</p>
            {#if (r.rows ?? []).some((z) => z.uebernommen != null)}
              <ul class="plain">{#each r.rows ?? [] as z (z.nr)}<li>{datum(z.posting_date ?? '')} · {z.name ?? z.remittance_info} · {geld(String(z.amount))} · {z.uebernommen ? t('vorgang.vorgelegt.neu.ok') : t('vorgang.vorgelegt.doppelt.ok')}</li>{/each}</ul>
            {:else if !v.buchungen.length}<p class="quiet">{t('vorgang.antwort.ohne_buchung')}</p>{/if}
          </div>
        {/each}
        {#if v.done && !nachRueckfrage}<p>{t('vorgang.erledigt', { grund: t(`grund.${v.done.reason}` as Key) })}{v.done.note ? ` · ${v.done.note}` : ''}</p>{/if}
      {/if}

      {#if bd || (bearbeitbar && beleg)}
        <form id="belegdaten" onsubmit={(e) => (e.preventDefault(), gebucht && bd ? (korrekturFrage = true) : speichern())}>
          <h3><Glosse text={t('vorgang.belegdaten')} /></h3>
          <!-- Unread: the dates the booking needs, then the amounts; the rest behind "Weitere Angaben" -->
          {@render kopfFelder(leer ? ['belegdatum', 'leistungsdatum'] : KOPF)}
          {#if bd?.felder.issuer_answer}<p class="quiet small" data-testid="aus-frueherer-antwort">{t('leistung.frueher')}</p>{/if}
          {#if bearbeitbar && monatOffen}<label class="check"><input type="checkbox" bind:checked={ganzerMonat} onchange={() => ganzerMonat && (f.leistungsdatum = text(fe.supply_to))} data-testid="ganzer-monat" /> <span>{t('leistung.ganzer_monat')}</span></label>{/if}
          {#if bearbeitbar && !f.leistungsdatum && tagVorschlag(error)}<div class="actions left"><button type="button" class="btn small" data-testid="leistung-vorschlag" use:tip={t('leistung.vorschlag.tip')} onclick={() => (f.leistungsdatum = tagVorschlag(error)!)}>{t('leistung.vorschlag.tag', { tag: datum(tagVorschlag(error)!) })}</button></div>{/if}
          {#if bearbeitbar && zahlungFolgt(error)}<div class="actions left" data-testid="invoice-follows"><button type="button" class="btn small" aria-pressed={!!rechnungZu} onclick={() => (rechnungZu = zahlungFolgt(error))}>{t('folgt.ja')}</button><button type="button" class="btn small" aria-pressed={rechnungZu === null} onclick={() => (rechnungZu = null)}>{t('folgt.nein')}</button></div>{/if}
          {#if bearbeitbar && fragtSteuerfrei(error)}<div class="actions left" data-testid="exempt-turnover"><button type="button" class="btn small" onclick={steuerfrei}>{t('steuerfrei.ja')}</button></div>{/if}
          {#if bearbeitbar && (fragtAnteil(error) || anteil)}<div class="actions left" data-testid="input-tax-share">{#each ['full', 'partial', 'none'] as const as x (x)}<button type="button" class="btn small" aria-pressed={anteil === x} onclick={() => (anteil = x)}>{t(`anteil.${x}`)}</button>{/each}</div>{/if}
          {#if bearbeitbar}<Lieferart bind:zeilen {error} />{/if}
          {#if bearbeitbar && fragtVorab(error)}<div class="actions left" data-testid="vorab"><button type="button" class="btn small" aria-pressed={vorab === 'payment'} onclick={() => (vorab = 'payment')}>{t('vorab.zahlung')}</button><button type="button" class="btn small" aria-pressed={vorab === 'supply'} onclick={() => (vorab = 'supply')}>{t('vorab.leistung')}</button></div>{/if}
          {#if bearbeitbar && vorsteuer && (f.erhalten || fragtErhalten(error))}<label class="field"><span use:tip={t('beleg.feld.rechnung_erhalten_am.tip')}>{t('beleg.feld.rechnung_erhalten_am')}</span><input type="date" bind:value={f.erhalten} required /></label>{/if}
          {#if bearbeitbar}
            <Zeilen bind:zeilen {liste} id="vg" waehrung={text(fe.waehrung) || undefined} />
            {#if zeilenPruefen}<p class="note">{t('vorgang.zeilen_pruefen')} <button type="button" class="btn" onclick={() => (bestaetigt.zeilen = true)}>{t('karte.stimmt')}</button></p>{/if}
          {:else}
            <!-- svelte-ignore a11y_no_noninteractive_tabindex (a scrolling region is reached by keyboard) -->
            <div class="rahmen-quer" tabindex="0" role="region" aria-label={t('vorgang.betraege')}>
            <table class="zeilen" aria-label={t('vorgang.betraege')}>
              <thead><tr><th scope="col"><Glosse text={t('beleg.feld.kategorie')} /></th><th scope="col">{t('beleg.feld.steuersatz')}</th><th scope="col" class="betrag">{t('beleg.feld.netto')}</th><th scope="col" class="betrag">{t('beleg.feld.steuer')}</th><th scope="col" class="betrag">{t('beleg.feld.brutto')}</th></tr></thead>
              <tbody>
                {#each zeilen as z, i (i)}
                  {@const w = wirksam(z, liste)}
                  <tr><td>{liste.find((k) => k.schluessel === z.kategorie)?.satz ?? z.kategorie}</td><td>{z.satz ? `${z.satz.replace(/\.0+$/, '')} %` : ''}</td><td class="betrag">{inWaehrung(w.netto)}</td><td class="betrag">{inWaehrung(w.steuer)}</td><td class="betrag">{inWaehrung(w.brutto)}</td></tr>
                {/each}
              </tbody>
            </table>
            </div>
          {/if}
          {#if zeilenGeaendert}
            <p class="quiet" data-testid="zeilen-geaendert">{t('mark.geaendert', { wer: vonWem(bd!.recorded_by), datum: datum(bd!.recorded_at, true), was: zeilenGeaendert })}</p>
          {/if}
          {#if bearbeitbar && !gebucht}
            <WieBezahlt bind:value={f.bezahlt} />
          {/if}
          {#if leer}<details class="weitere"><summary>{t('vorgang.weitere')}</summary>{@render kopfFelder(['aussteller', 'rechnungsnummer'])}</details>{/if}
          {#if bearbeitbar && bd}
            <label class="field"><span><Glosse text={t('vorgang.begruendung')} imLink /></span><input bind:value={f.begruendung} /></label>
          {/if}
          <Warnungen {warnungen} />
        </form>
      {/if}
    </div>
  </div>

  {#snippet foot()}
    {#if beleg && !privat()}<a class="link-btn" href={`#/verlauf?f.objekt_id=${beleg.beleg_id}`}>{t('log.dieses')}</a>{/if}
    {#if v && !privat()}
      {#if gebucht && !korrigieren}
        <button type="button" class="btn" onclick={() => (korrigieren = true)}>{t('vorgang.korrigieren')}</button>
      {/if}
      {#if !gebucht && v.state !== 'erledigt_ohne_buchung'}
        <button type="button" class="btn" onclick={() => (erledigenFrage = true)}>{t('vorgang.ohne_buchung')}</button>
      {/if}
      {#if bearbeitbar && (bd || gebucht)}
        <!-- booked without Belegdaten (by hand): saving them completes the Beleg, no Buchung changes -->
        <button type="submit" form="belegdaten" class="btn" disabled={busy}>{t(bd ? 'vorgang.korrektur_speichern' : 'er.belegdaten_speichern')}</button>
      {/if}
      {#if bearbeitbar && !gebucht && zeilen.length && !offen}
        <button type="button" class="btn primary" disabled={busy || pruefen.length > 0 || zeilenPruefen || frageOffen(zeilen, liste) || (leer && zeilen.every((z) => !z.brutto && !z.netto))} onclick={buchen}>{t(leer ? 'belege.buchen' : 'karte.passt')}</button>
      {/if}
    {/if}
  {/snippet}
</Sheet>

<Confirm bind:open={korrekturFrage} title={t('korrektur.frage')} action={t('korrektur.aktion')} onconfirm={() => speichern(true)}>
  <p>{t('korrektur.was')}</p>
</Confirm>

<NichtRelevant bind:open={erledigenFrage} vorgangId={v?.case_id ?? ''} titel={t('erledigen.frage')} ondone={() => (toast(t('toast.erledigt')), zaehlen(), go(close.slice(1)))} />

<style>
  /* Its intrinsic width is wider than a phone. */
  input[type='file'] {
    width: 100%;
    min-width: 0;
  }
  .kopf {
    display: flex;
    align-items: baseline;
    justify-content: space-between;
    gap: var(--s3);
    margin: 0 0 var(--s3);
  }
  .kopf .hero-betrag {
    margin: 0;
  }
  .weitere {
    margin-top: var(--s3);
  }
  .weitere summary {
    cursor: pointer;
    font-weight: var(--fw-bold);
  }
  .unten {
    align-self: end;
  }
</style>
