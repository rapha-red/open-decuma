<script lang="ts">
  import Glosse from '../lib/Glosse.svelte'
  // Verwaltung (Verwaltung 1, #134), a tab of Steuern: the overview with one next step per group,
  // Post vom Finanzamt (Bescheide with the Einspruchsfrist and the comparison), Zahlungen (the
  // payment plan) and the Antrag auf Dauerfristverlängerung (a Meldung: released by a person
  // with the second factor, filed by hand). Routes follow the prototype:
  // #/steuern/verwaltung, /post, /post/:id, /zahlungen, /antraege/dfv.
  import { reiter } from '../lib/reiter'
  import { command, query, hochladen, type Schemas } from '../lib/api'
  import { t, datum } from '../lib/i18n.svelte'
  import { seg, route, setQuery, href, quer } from '../lib/router.svelte'
  import { tip } from '../lib/tip'
  import { toast } from '../lib/toast.svelte'
  import { cent, dezimal, geld, shownNumber, typedNumber } from '../lib/buch'
  import { heute } from '../lib/mandant'
  import { app, flag } from '../lib/app.svelte'
  import type { Key } from '../lib/strings'
  import Refusal from '../lib/Refusal.svelte'
  import Quelle from '../lib/Quelle.svelte'
  import Icon from '../lib/Icon.svelte'
  import { kbUrl } from '../lib/kb'
  import Naechster from '../lib/Naechster.svelte'
  import Baum, { type Knoten } from '../lib/Baum.svelte'
  import { liste, speichern } from '../lib/liste'

  type Bescheid = Schemas['Bescheid']
  type Plan = Schemas['Plan']
  type Dfv = Schemas['Dfv']

  const s = $derived(seg())
  const teil = $derived(s[2] ?? '')
  const id = $derived(s[3] ?? '')
  const jahr = Number(heute().slice(0, 4))
  let error = $state<unknown>(null)
  let busy = $state(false)
  let neu = $state(0)

  let bescheide = $state<Bescheid[]>([])
  let plan = $state<Plan | null>(null)
  $effect(() => {
    void neu
    if (teil === 'antraege') return
    error = null
    query('bescheid.list', {}).then((r) => (bescheide = r), (e) => (error = e))
    if (teil === '' || teil === 'zahlungen') query('tax_payment.plan', { year: jahr }).then((r) => (plan = r), (e) => (error = e))
    if (teil === 'ausschuettung' && !id) query('distribution.available', { geschaeftsjahr: jahr - 1 }).then((r) => (rahmen = r), (e) => (error = e))
    if (teil === 'ausschuettung' && id) query('distribution.get_resolution', { id }).then((r) => (beschluss = r), (e) => (error = e))
    if (teil === 'ausschuettung') query('bank_account.list', {}).then((r) => ((konten = r.bank_accounts.filter((k) => !k.closed_on)), (konto ||= konten[0]?.bank_account_id ?? '')), () => {})
    if (teil === '' || teil === 'gruendung') query('formation.checklist', {}).then((r) => (gruendung = r), (e) => (error = e))
    if (teil === 'gruendung') query('opening_balance_sheet.get', { form: ebForm }).then((r) => (eb = r), () => (eb = null))
    if (teil === 'gruendung' && fb) query('submission.get', { id: fb.einreichung.id }).then((r) => fb && (fb.einreichung = r), () => {})
    if (teil === 'abschluss') {
      query('gesellschafter.status', {}).then((r) => (stand = r), (e) => (error = e))
      query('androhung.list', {}).then((r) => (androhungen = r), () => {})
      query('closing.feststellungsbeschluss', { geschaeftsjahr: jahr - 1 }).then((r) => (fest = r), () => (fest = null))
      query('submission.list', {}).then((r) => (trEinr = r.find((x) => x.formular === 'transparenzregister' && x.state !== 'eingereicht') ?? null), () => {})
    }
    if (teil === '')
      query('obligation.calendar', { year: jahr }).then((r) => {
        kalender = r
        beginn = r.first_fiscal_year_start ?? ''
        const a = r.angaben
        const de = (x?: string | number | null) => (x != null ? String(x).replace('.', ',') : '')
        ant = { kuenstlersozialabgabe_grundlage: a.kuenstlersozialabgabe_grundlage ?? '' }
        for (const [j, x] of [[jahr - 1, r.angaben_vorjahr], [jahr, a]] as const)
          for (const k of ['erloese_nichtunternehmer_eu', 'versendungen_eu', 'eingaenge_eu'] as const) ant[`${k}:${j}`] = de(x[k])
        sv = { gruppen: [...(a.pension_groups ?? [])], an: !!a.employs_insured_staff, seit: a.self_employed_since ?? '', kseit: a.artistic_activity_since ?? '', eink: de(a.expected_artistic_income), ksk: a.insured_through_ksk == null ? '' : String(a.insured_through_ksk), status: !!a.asks_about_employment_status }
      }, (e) => (error = e))
    if (teil === 'zahlungen' && estStand >= 0) query('tax_payment.outlook', { year: jahr, ...(schwelleGesetzt ? { schwelle: dez(schwelleGesetzt) } : {}) }).then((r) => ((ausblick = r), estLaden(r.estimate_inputs)), () => {})
    if (teil === 'zahlungen') query('bank_account.list', {}).then((r) => ((konten = r.bank_accounts.filter((k) => !k.closed_on)), (konto ||= konten[0]?.bank_account_id ?? '')), (e) => (error = e))
  })

  async function tun(f: () => Promise<unknown>, ok?: string) {
    busy = true
    error = null
    try {
      await f()
      if (ok) toast(ok)
      neu++
    } catch (e) {
      error = e
    } finally {
      busy = false
    }
  }

  const offenePost = $derived(bescheide.filter((b) => !b.bestaetigt))
  const offeneZahlungen = $derived((plan?.rows ?? []).filter((z) => z.state === 'offen' && z.due && z.due >= heute()))
  const st = (x: string) => t(`vw.st.${x}` as Key) || x

  // ---------- Post ----------
  const bescheid = $derived(bescheide.find((b) => b.id === id))
  let form = $state({ steuerart: 'koerperschaftsteuer', jahr: String(jahr - 1), art: 'jahresbescheid', datum: heute(), bekanntgabeweg: 'post' as 'post' | 'elektronisch' | 'datenabruf' })
  let formAuf = $state(false)
  const erfassen = (ev: SubmitEvent) => {
    ev.preventDefault()
    tun(async () => {
      const b = await command('bescheid.record', { steuerart: form.steuerart, year: Number(form.jahr), kind: form.art, date: form.datum, bekanntgabeweg: form.bekanntgabeweg, ...(belegId ? { beleg_id: belegId } : {}) })
      formAuf = false
      belegId = null
      location.hash = `#/steuern/verwaltung/post/${b.id}`
    }, t('toast.gespeichert'))
  }
  // Bescheid erfassen (#58): the files of one Bescheid (a PDF, a scan or several photos) become one
  // document; the installation's reader, if any, reads it and the filed Meldung is proposed. The read
  // values are taken over only with "Passt"; without a reader the values are typed.
  let gelesen = $state<Schemas['BescheidRead'] | null>(null)
  let wahl = $state<Schemas['BescheidFiled'] | null>(null)
  let anders = $state(false)
  let belegId = $state<string | null>(null)
  let belegSeiten = $state(0)
  let ziehen = $state(false)
  let bDatei = $state<HTMLInputElement>()
  let lz = $state({ datum: '', art: 'jahresbescheid', weg: 'post' as 'post' | 'elektronisch' | 'datenabruf', rows: {} as Record<string, string> })
  const zuText = (f: Schemas['BescheidFiled']) => t('vw.post.zu', { steuer: st(f.steuerart), jahr: f.year }) + (f.person ? ` · ${f.meldung}` : '')
  const ablegen = (files: FileList | null | undefined) => {
    const fs = [...(files ?? [])]
    if (!fs.length) return
    tun(async () => {
      const pages: string[] = []
      for (const f of fs) pages.push((await hochladen(f)).hash)
      const r = await command('bescheid.read', { pages }, { idempotencyKey: crypto.randomUUID() })
      const g = r.reading
      if (!g) {
        gelesen = null
        belegId = r.beleg_id
        belegSeiten = r.pages
        formAuf = true
        toast(t('vw.post.abgelegt', { n: r.pages }))
        return
      }
      gelesen = r
      wahl = r.assignment?.proposed ?? null
      anders = !wahl
      lz = { datum: g.date?.value ?? '', art: g.kind?.value ?? 'jahresbescheid', weg: 'post', rows: Object.fromEntries((g.rows ?? []).map((z) => [z.key, shownNumber(z.amount.value)])) }
      toast(r.pages > 1 ? t('vw.post.fotos', { n: r.pages }) : t('vw.post.gelesen1'))
    })
  }
  const uebernehmen = (ev: SubmitEvent) => {
    ev.preventDefault()
    const w = wahl
    const g = gelesen
    if (!w || !g) return
    tun(async () => {
      const rows = Object.fromEntries(Object.entries(lz.rows).filter(([, v]) => v.trim()).map(([k, v]) => [k, typedNumber(v)]))
      const b = await command('bescheid.record', { steuerart: w.steuerart, year: w.year, kind: lz.art, date: lz.datum, bekanntgabeweg: lz.weg, beleg_id: g.beleg_id, angaben: { rows, ...(w.person ? { person: w.person } : {}) } })
      gelesen = null
      location.hash = `#/steuern/verwaltung/post/${b.id}`
    }, t('toast.gespeichert'))
  }

  // ---------- Zahlungen ----------
  const filter = $derived(route.query['f.zustand'] ?? 'offen')
  const zahlZeilen = $derived((plan?.rows ?? []).filter((z) => filter === 'alle' || z.state === filter))
  let bezahlt = $state<Record<string, string>>({})
  let konten = $state<Schemas['Bankkonto'][]>([])
  let konto = $state('')
  const vermerken = (schluessel: string) => tun(() => command('tax_payment.record', { year: jahr, schluessel: schluessel, paid_on: bezahlt[schluessel] || heute(), bank_account_id: konto }), t('toast.gespeichert')).then(() => (offenFuer = ''))
  const abgleichen = (schluessel: string, umsatz_id: string, offen: boolean) => tun(() => command('tax_payment.reconcile', { year: jahr, schluessel: schluessel, bank_transaction_id: umsatz_id, ...(offen ? { paid_on: bezahlt[schluessel] || heute() } : {}) }), t('toast.gespeichert'))
  let offenFuer = $state('')
  let ausblick = $state<Schemas['Ausblick'] | null>(null)
  let schwelle = $state('')
  let schwelleGesetzt = $state('')
  // Statements of the estimate of a person (#207), stored per year (tax_payment.set_estimate_input).
  let prognose = $state('')
  let weitere = $state('')
  let estStand = $state(0)
  const dez = (s: string) => s.replace(/\./g, '').replace(',', '.')
  const estSetzen = (kind: Schemas['InputKind'], value: Record<string, unknown> | null, betrieb_id?: string) =>
    tun(() => command('tax_payment.set_estimate_input', { year: jahr, kind, value, ...(betrieb_id ? { betrieb_id } : {}) }).then(() => estStand++), t('toast.gespeichert'))
  // The further statements (#228), as typed: amounts in the notation of the UI language, empty is
  // not stated. A form with nothing stated takes the statement back.
  const LOHN = ['income', 'lohnsteuer', 'solidaritaetszuschlag', 'kirchensteuer', 'pension_employee', 'pension_employer'] as const
  const VORSORGE = ['altersvorsorge', 'kv', 'pv', 'sonstige'] as const
  const LAENDER = ['BW', 'BY', 'BE', 'BB', 'HB', 'HH', 'HE', 'MV', 'NI', 'NW', 'RP', 'SL', 'SN', 'ST', 'SH', 'TH']
  let lohn = $state<Record<string, string>>({})
  let vorsorge = $state<Record<string, string>>({})
  let vorsorgeJa = $state({ krankengeld: false, zuschuss: false })
  let kirche = $state({ member: '', land: '', rk: '', postcode: '' })
  let gewerbe = $state<Record<string, { financing_costs: string; holdings: boolean; real_estate: boolean }>>({})
  // The spouse under Zusammenveranlagung (#32): income, contributions, church, as typed.
  let egLohn = $state<Record<string, string>>({})
  let egVorsorge = $state<Record<string, string>>({})
  let eg = $state({ in_tariff: '', church_member: '', same_church: false, church_tax: '', krankengeld: false, zuschuss: false })
  const gewerbeBetriebe = $derived((app.info?.betriebe ?? []).filter((b) => b.taetigkeitsart === 'gewerbebetrieb'))
  function estLaden(inputs: Schemas['StoredInput'][]) {
    const v = (k: string, b?: string) => (inputs.find((x) => x.kind === k && (x.betrieb_id ?? undefined) === b)?.value ?? null) as Record<string, string | boolean | null> | null
    const zahl_ = (x: unknown) => (x == null ? '' : shownNumber(String(x)))
    const b0 = app.info?.betriebe[0]?.id
    prognose = zahl_(b0 && v('forecast', b0)?.profit)
    weitere = zahl_(v('other_income')?.amount)
    const l = v('wages')
    lohn = Object.fromEntries([...LOHN.map((k) => [k, zahl_(l?.[k])]), ['pension_cap_reduced', l?.pension_cap_reduced == null ? '' : String(l.pension_cap_reduced)]])
    const o = v('vorsorge')
    vorsorge = Object.fromEntries(VORSORGE.map((k) => [k, zahl_(o?.[k])]))
    vorsorgeJa = { krankengeld: !!o?.krankengeld, zuschuss: !!o?.zuschuss }
    const c = v('church')
    kirche = { member: c ? String(c.member) : '', land: String(c?.land ?? ''), rk: c?.roman_catholic == null ? '' : String(c.roman_catholic), postcode: String(c?.postcode ?? '') }
    const s = v('spouse') as { income?: { wages?: Record<string, string | boolean | null>; in_tariff?: string }; vorsorge?: Record<string, string | boolean>; church_member?: boolean | null; same_church?: boolean; church_tax_last_bescheid?: string | null } | null
    const sl = s?.income?.wages
    egLohn = Object.fromEntries([...LOHN.map((k) => [k, zahl_(sl?.[k])]), ['pension_cap_reduced', sl?.pension_cap_reduced == null ? '' : String(sl.pension_cap_reduced)]])
    egVorsorge = Object.fromEntries(VORSORGE.map((k) => [k, zahl_(s?.vorsorge?.[k])]))
    eg = { in_tariff: zahl_(s?.income?.in_tariff), church_member: s?.church_member == null ? '' : String(s.church_member), same_church: !!s?.same_church, church_tax: zahl_(s?.church_tax_last_bescheid), krankengeld: !!s?.vorsorge?.krankengeld, zuschuss: !!s?.vorsorge?.zuschuss }
    estInputs = inputs
  }
  let estInputs = $state<Schemas['StoredInput'][]>([])
  // The facts per Gewerbebetrieb, once both the statements and the Betriebe are read.
  $effect(() => {
    gewerbe = Object.fromEntries(gewerbeBetriebe.map((b) => {
      const g = estInputs.find((x) => x.kind === 'business' && x.betrieb_id === b.id)?.value as Record<string, string | boolean | null> | undefined
      return [b.id, { financing_costs: g?.financing_costs == null ? '' : shownNumber(String(g.financing_costs)), holdings: !!g?.holdings, real_estate: !!g?.real_estate }]
    }))
  })
  const betraege = (keys: readonly string[], x: Record<string, string>) => Object.fromEntries(keys.filter((k) => x[k]).map((k) => [k, typedNumber(x[k])]))
  const lohnSpeichern = () => {
    const b = betraege(LOHN, lohn)
    estSetzen('wages', b.income ? { ...b, ...(lohn.pension_cap_reduced ? { pension_cap_reduced: lohn.pension_cap_reduced === 'true' } : {}) } : null)
  }
  const vorsorgeSpeichern = () => {
    const b = betraege(VORSORGE, vorsorge)
    estSetzen('vorsorge', Object.keys(b).length ? { ...b, ...vorsorgeJa } : null)
  }
  const kircheSpeichern = () =>
    estSetzen('church', !kirche.member ? null : kirche.member === 'false' ? { member: false } : {
      member: true, land: kirche.land,
      ...(kirche.land === 'BW' && kirche.rk ? { roman_catholic: kirche.rk === 'true' } : {}),
      ...(kirche.land === 'BW' && kirche.postcode ? { postcode: kirche.postcode.trim() } : {}),
    })
  // A spouse without income is a statement too: the form always saves; "Zurücknehmen" takes it back.
  const ehegatteSpeichern = () => {
    const l = betraege(LOHN, egLohn)
    const vb = betraege(VORSORGE, egVorsorge)
    estSetzen('spouse', {
      income: {
        ...(l.income ? { wages: { ...l, ...(egLohn.pension_cap_reduced ? { pension_cap_reduced: egLohn.pension_cap_reduced === 'true' } : {}) } } : {}),
        ...(eg.in_tariff ? { in_tariff: typedNumber(eg.in_tariff) } : {}),
      },
      ...(Object.keys(vb).length ? { vorsorge: { ...vb, krankengeld: eg.krankengeld, zuschuss: eg.zuschuss } } : {}),
      ...(eg.church_member ? { church_member: eg.church_member === 'true' } : {}),
      same_church: eg.church_member === 'true' && eg.same_church,
      ...(eg.church_tax ? { church_tax_last_bescheid: typedNumber(eg.church_tax) } : {}),
    })
  }
  const EG_CODES = ['estimate_married', 'estimate_church_joint', 'estimate_church_last_bescheid']
  const gewerbeSpeichern = (id: string) => {
    const g = gewerbe[id]
    estSetzen('business', g.financing_costs || g.holdings || g.real_estate ? { ...(g.financing_costs ? { financing_costs: typedNumber(g.financing_costs) } : {}), holdings: g.holdings, real_estate: g.real_estate } : null, id)
  }
  // The screen that answers an open point of the estimate (the texts name no Command, D-262).
  const EST_LINK: Record<string, [string, Key]> = {
    estimate_activity: ['#/steuern/einstellungen', 'vw.est.link.einstellungen'],
    estimate_hebesatz: ['#/steuern/jahresabschluss', 'vw.est.link.abschluss'],
    estimate_prepayments: ['#/steuern/verwaltung/post', 'vw.est.link.post'],
    estimate_reduction: ['#/steuern/verwaltung/antraege/vz', 'vw.z2.anpassen'],
  }
  const BASIS = { projection: 'vw.est.basis.projection', forecast: 'vw.est.basis.forecast', questionnaire: 'vw.est.basis.questionnaire', previous_year: 'vw.est.basis.previous_year', full_year: 'vw.est.basis.full_year' } as const
  // The taxes the Mandant pays (#229: by Mandantenart and activity, from the plan).
  const EMPF = $derived((plan?.taxes ?? []).map((x) => [x, x === 'gewerbesteuer' ? 'gemeinde' : 'finanzamt'] as const))
  const mandat = (st_: string) => !!plan?.empfaenger.find((e) => e.steuerart === st_)?.sepa_mandat
  const mandatSetzen = (steuerart: string, stelle: 'finanzamt' | 'gemeinde', sepa_mandat: boolean) => tun(() => command('tax_payment.set_recipient', { steuerart, stelle, sepa_mandat, valid_from: heute() }), t('toast.gespeichert'))

  // ---------- further duties (Feststellung and Offenlegung live in Steuern > Jahresabschluss) ----------
  let kalender = $state<Schemas['Kalender'] | null>(null)
  /** The duties whose topic has a document in the public knowledge base: a small link, no legal text in the app. */
  const KB_THEMA: Record<string, string> = { offenlegung: 'playbooks/offenlegung-unternehmensregister.md' }
  let grundFuer = $state('')
  let grund = $state('')
  const zuruecklegen = (pflicht: string) => tun(() => command('obligation.set_aside', { pflicht, reason: grund }), t('toast.gespeichert')).then(() => (grundFuer = ''))
  const aufnehmen = (pflicht: string) => tun(() => command('obligation.restore', { pflicht }), t('toast.gespeichert'))
  // The answers to the questions of the triggers from the books (amounts typed in German notation,
  // One-Stop-Shop and Intrastat per year as `key:year`).
  let ant = $state<Record<string, string>>({})
  // The start of the first Geschäftsjahr: duties of earlier years are not listed.
  let beginn = $state('')
  const beginnSetzen = (ev: SubmitEvent) => (ev.preventDefault(), tun(() => command('obligation.set_inputs', { first_fiscal_year_start: beginn }), t('toast.gespeichert')))
  const zahl = (x: string) => x.replace(/\./g, '').replace(',', '.')
  const antworten = (id: string) =>
    tun(async () => {
      if (id === 'kuenstlersozialabgabe') {
        if (ant.kuenstlersozialabgabe_grundlage) await command('obligation.set_inputs', { kuenstlersozialabgabe_grundlage: ant.kuenstlersozialabgabe_grundlage as 'abs1' })
        return
      }
      const keys = id === 'oss' ? ['erloese_nichtunternehmer_eu'] : ['versendungen_eu', 'eingaenge_eu']
      for (const j of [jahr - 1, jahr]) {
        const p = Object.fromEntries(keys.filter((k) => ant[`${k}:${j}`]).map((k) => [k, zahl(ant[`${k}:${j}`])]))
        if (Object.keys(p).length) await command('obligation.set_inputs', { year: j, ...p })
      }
    }, t('toast.gespeichert'))

  // The answers of a self-employed person behind the social insurance entries (#214).
  const GRUPPEN = ['teaching', 'care', 'midwife', 'artist_or_publicist', 'handwerk', 'one_client'] as const
  let sv = $state({ gruppen: [] as string[], an: false, seit: '', kseit: '', eink: '', ksk: '', status: false })
  let svAuf = $state('')
  const svAntworten = (id: string) =>
    tun(async () => {
      await command(
        'obligation.set_inputs',
        id === 'kuenstlersozialkasse'
          ? { year: jahr, ...(sv.kseit ? { artistic_activity_since: sv.kseit } : {}), ...(sv.eink ? { expected_artistic_income: zahl(sv.eink) } : {}), ...(sv.ksk ? { insured_through_ksk: sv.ksk === 'true' } : {}) }
          : { pension_groups: sv.gruppen as (typeof GRUPPEN)[number][], employs_insured_staff: sv.an, asks_about_employment_status: sv.status, ...(sv.seit ? { self_employed_since: sv.seit } : {}) },
      )
      svAuf = ''
    }, t('toast.gespeichert'))

  // ---------- Gewinnausschüttung ----------
  let rahmen = $state<Schemas['Rahmen'] | null>(null)
  let beschluss = $state<Schemas['Beschluss'] | null>(null)
  let aus = $state({ betrag: '', beschluss_am: heute(), auszahlungstag: '' })
  let ges = $state([{ name: '', anteil_prozent: '100' }])
  let signiertAm = $state(heute())
  let signiert = $state<File | null>(null)
  const beschliessen = (ev: SubmitEvent) => {
    ev.preventDefault()
    tun(async () => {
      const b = await command('distribution.resolve', { geschaeftsjahr: jahr - 1, beschluss_am: aus.beschluss_am, amount: typedNumber(aus.betrag), ...(aus.auszahlungstag ? { auszahlungstag: aus.auszahlungstag } : {}), gesellschafter: ges.map((g) => ({ ...g, anteil_prozent: typedNumber(g.anteil_prozent) })) })
      location.hash = `#/steuern/verwaltung/ausschuettung/${b.id}`
    }, t('toast.gespeichert'))
  }
  const unterschreiben = (ev: SubmitEvent) => {
    ev.preventDefault()
    tun(async () => {
      const d = await hochladen(signiert!)
      const b = await command('beleg.deliver', { pages: [d.hash] })
      await command('distribution.record_signed', { id, am: signiertAm, beleg_id: b.beleg_id })
    }, t('toast.gespeichert'))
  }
  const ausBuchen = () => tun(() => command('distribution.post', { beschluss_id: id, bank_account_id: konto }), t('toast.gespeichert'))

  // ---------- Anträge (Einreichungen) ----------
  const FORM: Record<string, string> = { frist: 'fristverlaengerung', vz: 'vorauszahlung_anpassen', bank: 'bankverbindung', adresse: 'adresse', nachricht: 'sonstige_nachricht' }
  const ROUTE = Object.fromEntries(Object.entries(FORM).map(([r, f]) => [f, r]))
  let katalog = $state<Schemas['Katalogeintrag'][]>([])
  let einr = $state<Schemas['Einreichung'] | null>(null)
  let eingaben_ = $state<Schemas['Einreichung'][]>([])
  let hinweise = $state<string[]>([])
  let af = $state<Record<string, string>>({ steuerart: 'koerperschaftsteuer', jahr: String(jahr), bis: '', begruendung: '', einkommen: '', anschrift: '', ereignis_am: heute(), betreff: '', text: '' })
  let sitz = $state(true)
  let verl = $state({ geschaeftsleitung_verlegt_am: '', sitz_eingetragen_am: '', beschlossen_am: '', neuer_sitz: '', neues_finanzamt: '' })
  let anGeprueft = $state(false)
  let ein = $state({ am: heute(), referenz: '' })
  let antw = $state({ ergebnis: 'bewilligt', am: heute(), gewaehrter_tag: '' })
  // Every Antrag starts empty: what was typed for one never shows in another.
  $effect(() => {
    void id
    af = { steuerart: 'koerperschaftsteuer', jahr: String(jahr), bis: '', begruendung: '', einkommen: '', anschrift: '', ereignis_am: heute(), betreff: '', text: '' }
    sitz = true
    verl = { geschaeftsleitung_verlegt_am: '', sitz_eingetragen_am: '', beschlossen_am: '', neuer_sitz: '', neues_finanzamt: '' }
    anGeprueft = false
    ein = { am: heute(), referenz: '' }
    antw = { ergebnis: 'bewilligt', am: heute(), gewaehrter_tag: '' }
    hinweise = []
  })
  $effect(() => {
    void neu
    if (teil !== 'antraege' || id === 'dfv') return
    error = null
    query('antrag.catalog', {}).then((r) => (katalog = r), (e) => (error = e))
    if (!id) query('submission.list', {}).then((r) => (eingaben_ = r.filter((x) => x.kind === 'antrag')), () => {})
    if (id === 'bank') query('bank_account.list', {}).then((r) => ((konten = r.bank_accounts.filter((k) => !k.closed_on)), (konto ||= konten[0]?.bank_account_id ?? '')), () => {})
    const e = route.query.e
    if (e) query('submission.get', { id: e }).then((r) => (einr = r), (x) => (error = x))
    else einr = null
  })
  const antragDaten = (f: string) =>
    f === 'fristverlaengerung'
      ? { steuerart: af.steuerart, year: Number(af.jahr), bis: af.bis, rationale: af.begruendung }
      : f === 'vorauszahlung_anpassen'
        ? { steuerart: af.steuerart, year: Number(af.jahr), ...(af.einkommen ? { einkommen: typedNumber(af.einkommen) } : {}), rationale: af.begruendung }
        : f === 'bankverbindung'
          ? { bank_account_id: konto }
          : f === 'adresse'
            ? sitz ? { postal_address: af.anschrift, sitzverlegung: true } : { postal_address: af.anschrift, event_on: af.ereignis_am }
            : { subject: af.betreff, text: af.text }
  const antragVorbereiten = (ev: SubmitEvent) => {
    ev.preventDefault()
    const f = FORM[id]
    tun(async () => {
      // A move: its days go into the master data first (each raises its Frist), then the notice is drafted from them.
      if (f === 'adresse' && sitz) {
        const v = Object.fromEntries(Object.entries(verl).filter(([, x]) => x.trim()))
        await command('master_data.set', { sitzverlegung: v })
      }
      const r = await command('antrag.prepare', { formular: f, ...antragDaten(f) } as never)
      hinweise = r.notices
      setQuery({ e: r.einreichung.id })
    }, t('toast.gespeichert'))
  }

  // ---------- Einspruch ----------
  const OFFEN = ['Umfang', 'Begründung', 'Beweismittel']
  let einspruch = $state<Schemas['Einreichung'] | null>(null)
  let ergaenzt = $state<Record<string, string>>({})
  $effect(() => {
    void neu
    const e = teil === 'post' && s[4] === 'einspruch' ? bescheid?.einspruch_id : null
    if (e) query('submission.get', { id: e }).then((r) => ((einspruch = r), (ergaenzt = Object.fromEntries((r.content.felder ?? []).filter(([k]) => OFFEN.includes(k))))), (x) => (error = x))
  })
  const einspruchSpeichern = (ev: SubmitEvent) => {
    ev.preventDefault()
    const e = einspruch!
    const felder = (e.content.felder ?? []).map(([k, v]) => [k, OFFEN.includes(k) ? (ergaenzt[k] ?? '') : v] as [string, string])
    tun(() => command('submission.update', { id: e.id, content: { ...e.content, felder } }), t('toast.gespeichert'))
  }

  // ---------- around the Jahresabschluss ----------
  let stand = $state<Schemas['Anteilsstand'] | null>(null)
  let androhungen = $state<Schemas['Androhung'][]>([])
  let fest = $state<Schemas['Feststellungsbeschluss'] | null>(null)
  const gfLeer = () => ({ name: '', kind: 'natuerliche_person', shares: [{ number: '1', nominal: '' }], valid_from: heute(), wohnort: '', staatsangehoerigkeiten: '' })
  let gf = $state(gfLeer())
  // The numbered Geschäftsanteile of the Gesellschafterliste; the Command adds them up.
  const gesErfassen = (ev: SubmitEvent) => {
    ev.preventDefault()
    const shares = gf.shares.filter((x) => x.nominal.trim()).map((x) => ({ number: Number(x.number), nominal: x.nominal.replace(/\./g, '').replace(',', '.') }))
    const p = { ...gf, kind: gf.kind as 'natuerliche_person', shares, wohnort: gf.wohnort || undefined, staatsangehoerigkeiten: gf.staatsangehoerigkeiten.split(',').map((x) => x.trim()).filter(Boolean) }
    tun(() => command('gesellschafter.record', p), t('toast.gespeichert')).then(() => (gf = gfLeer()))
  }
  let listeAm = $state(heute())
  const listeFesthalten = (ev: SubmitEvent) => {
    ev.preventDefault()
    tun(() => command('gesellschafterliste.record_filed', { filed_on: listeAm }), t('toast.gespeichert'))
  }
  let andro = $state({ geschaeftsjahr: String(jahr - 2), zugang_am: heute(), betrag: '' })
  const androErfassen = (ev: SubmitEvent) => {
    ev.preventDefault()
    tun(() => command('androhung.record', { geschaeftsjahr: Number(andro.geschaeftsjahr), zugang_am: andro.zugang_am, amount: andro.betrag.replace(/\./g, '').replace(',', '.') }), t('toast.gespeichert'))
  }
  const trMitteilen = () => tun(async () => { const e = await command('submission.prepare', { kind: 'registermitteilung', formular: 'transparenzregister', content: { felder: (stand?.gesellschafter ?? []).filter((g) => g.kind === 'natuerliche_person').map((g) => [g.name, [`${g.percent} %`, g.date_of_birth ? datum(g.date_of_birth) : '', g.wohnort ?? '', (g.staatsangehoerigkeiten ?? []).join(', ')].filter(Boolean).join(' · ')] as [string, string]), text: '', anlagen: [] } }); trEinr = e }, t('toast.gespeichert'))
  let trEinr = $state<Schemas['Einreichung'] | null>(null)

  // ---------- Gründung ----------
  let gruendung = $state<Schemas['Gruendungscheckliste'] | null>(null)
  let gt = $state<Record<string, string>>({})
  // Every day of the form, the stored value unless changed: the Command replaces the days.
  const gruendungSetzen = (ev: SubmitEvent) => {
    ev.preventDefault()
    const alt = (gruendung?.tage ?? {}) as Record<string, string | null | undefined>
    const tage: Record<string, unknown> = Object.fromEntries(['beurkundung', 'eintragung', 'start', 'erste_einstellung', 'gewerbeanzeige_am', 'voraussichtliche_steuer', 'start_kind', 'previous_year_vat', 'earlier_activity_start'].map((k) => [k, gt[k] ?? alt[k] ?? '']).filter(([, v]) => v))
    const vorher = gt.already_unternehmer ?? (alt.already_unternehmer == null ? '' : String(alt.already_unternehmer))
    if (vorher) tage.already_unternehmer = vorher === 'true'
    tun(() => command('formation.start', tage as never), t('toast.gespeichert')).then(() => (gt = {}))
  }
  const vazText = (v: string) => t(`vw.g2.vaz.${v}` as Key)
  const vazBestaetigen = (v: string) => tun(() => command('master_data.set_from', { valid_from: gruendung!.tage.start!, voranmeldungszeitraum: v as 'monat' }), t('toast.gespeichert'))
  let fbf = $state<Record<string, string>>({ taetigkeit: '', umsatz_gruendungsjahr: '', umsatz_folgejahr: '', zahllast: '', arbeitnehmer: '', lohnsteuer: '', ust_idnr_beantragen: '' })
  let fb = $state<Schemas['Fragebogen'] | null>(null)
  const fragebogen = (ev: SubmitEvent) => {
    ev.preventDefault()
    const p: Record<string, unknown> = { taetigkeit: fbf.taetigkeit }
    for (const k of ['umsatz_gruendungsjahr', 'umsatz_folgejahr', 'zahllast', 'lohnsteuer']) if (fbf[k]) p[k] = fbf[k].replace(/\./g, '').replace(',', '.')
    if (fbf.arbeitnehmer) p.employee = Number(fbf.arbeitnehmer)
    if (fbf.ust_idnr_beantragen) p.ust_idnr_beantragen = fbf.ust_idnr_beantragen === 'ja'
    tun(async () => (fb = await command('formation.prepare_fragebogen', p as never)), t('toast.gespeichert'))
  }

  // ---------- Fragebogen as the ELSTER data set (formation.fragebogen_file): questions or the file ----------
  type FsePerson = { first_name: string; last_name: string; date_of_birth: string; street: string; postcode: string; city: string }
  let fse = $state<Record<string, string>>({ finanzamt: '', profit1: '', profit2: '', kleinunternehmer: '', besteuerung: '', einlage: '', sacheinlage: '', eingezahlt: '', treuhand: '', gewinnermittlung: '', religion: '' })
  let fseKeineStnr = $state(false)
  const eun = $derived(app.info?.mandantenart === 'natuerliche_person')
  // An Einzelunternehmen starts new, by a takeover or a relocation; a company new or as Vorratsgesellschaft or Firmenmantel.
  const beginnArten = $derived(eun ? ['new', 'takeover', 'relocation'] : ['new', 'vorratsgesellschaft', 'firmenmantel'])
  const gruendungTage = $derived(eun ? (['start'] as const) : (['beurkundung', 'eintragung', 'start'] as const))
  let fsePersonen = $state<FsePerson[]>([{ first_name: '', last_name: '', date_of_birth: '', street: '', postcode: '', city: '' }])
  let fseErgebnis = $state<Schemas['FragebogenDatei'] | null>(null)
  let fseError = $state<unknown>(null)
  const betragText = (x: string) => x.replace(/\./g, '').replace(',', '.')
  const fseDatei = () =>
    tun(async () => {
      fseError = null
      const p: Record<string, unknown> = { taetigkeit: fbf.taetigkeit, no_steuernummer_confirmed: fseKeineStnr }
      for (const [k, v] of [['umsatz_gruendungsjahr', fbf.umsatz_gruendungsjahr], ['umsatz_folgejahr', fbf.umsatz_folgejahr], ['zahllast', fbf.zahllast], ['lohnsteuer', fbf.lohnsteuer], ['profit_start_year', fse.profit1], ['profit_next_year', fse.profit2], ['eingezahlt', fse.eingezahlt]]) if (v) p[k] = betragText(v)
      if (fbf.arbeitnehmer) p.employee = Number(fbf.arbeitnehmer)
      if (fbf.ust_idnr_beantragen) p.ust_idnr_beantragen = fbf.ust_idnr_beantragen === 'ja'
      for (const k of ['finanzamt', 'kleinunternehmer', 'besteuerung', 'einlage', 'sacheinlage', 'gewinnermittlung', 'religion']) if (fse[k]) p[k] = fse[k]
      if (fse.treuhand) p.treuhand = fse.treuhand === 'ja'
      p.persons = fsePersonen
        .filter((x) => x.last_name || x.first_name)
        .map((x) => ({ first_name: x.first_name, last_name: x.last_name, date_of_birth: x.date_of_birth || null, ...(x.street || x.postcode || x.city ? { address: { street: x.street, postcode: x.postcode, city: x.city } } : {}) }))
      try {
        const r = await query('formation.fragebogen_file', p as never)
        fseErgebnis = r
        if (r.content && r.file_name) speichern(new Blob([r.content], { type: r.media_type }), r.file_name)
      } catch (e) {
        fseError = e
      }
    })

  // ---------- Eröffnungsbilanz: the opening Buchung as a statement, as PDF and as E-Bilanz ----------
  let eb = $state<Schemas['OpeningBalanceSheet'] | null>(null)
  // "übermittelt für dich" only with a transmission way switched on; otherwise prepared and sent by the person.
  const uebermittelt = $derived(flag('eric') || flag('auftrag'))
  let ebForm = $state<'klein' | 'kleinst'>('klein')
  let ebAuf = $state<Record<string, boolean>>({})
  type K = Schemas['Knoten']
  const ebBaum = (k: K): Knoten => ({ id: k.position, name: k.name, wert: k.wert, vergleich: k.vergleich, summe: k.total, kinder: k.kinder.map(ebBaum), konten: k.konten })
  const ebKonto = (k: string) => href(`/auswertungen/bilanz/${k}`, { zr: 'eigen', von: eb?.stichtag, bis: eb?.stichtag })
  // A refusal of the downloads shows beside their buttons, not at the top of the long screen.
  let ebError = $state<unknown>(null)
  const ebTun = (f: () => Promise<void>) =>
    tun(async () => {
      ebError = null
      try {
        await f()
      } catch (e) {
        ebError = e
      }
    })
  const ebPdf = () =>
    ebTun(async () => {
      const r = await query('opening_balance_sheet.get', { form: ebForm, format: 'pdf' })
      if (r.file) speichern(new Blob([Uint8Array.from(atob(r.file.content), (c) => c.charCodeAt(0))], { type: r.file.media_type }), r.file.file_name)
    })
  const ebXbrl = () =>
    ebTun(async () => {
      const d = await query('opening_balance_sheet.export_ebilanz', {})
      speichern(new Blob([d.content], { type: d.media_type }), d.file_name)
    })

  // The form of the opening Buchung (eroeffnungsbilanz.post): the lines the person confirms, the
  // founding document as Beleg (picked or uploaded here), Soll equal to Haben before it is sent.
  type EbZ = { konto: string; seite: 'soll' | 'haben'; betrag: string }
  let ebZeilen = $state<EbZ[]>([{ konto: '', seite: 'soll', betrag: '' }, { konto: '', seite: 'haben', betrag: '' }])
  let ebTag = $state('')
  let ebBeleg = $state('')
  let ebDatei = $state<FileList | null>(null)
  let ebKonten = $state<Schemas['Konto'][]>([])
  let ebBelege = $state<Schemas['Belegzeile'][]>([])
  // Only where an Eröffnungsbilanz is due: in a Gründung when its checklist has the step (an
  // Einzelunternehmen with an EÜR has none, vw-gruend-019), else for a Mandant keeping books; the
  // form where the opening Buchung is still to come (in Gründung, or no Buchungen yet).
  let ebBuchungen = $state<number | null>(null)
  const ebPflicht = $derived(gruendung?.in_gruendung ? gruendung.steps.some((x) => x.id === 'eroeffnungsbilanz') : app.info?.bilanz !== false)
  const ebNeu = $derived(ebPflicht && (!!gruendung?.in_gruendung || ebBuchungen === 0))
  $effect(() => {
    if (teil !== 'gruendung' || eb) return
    liste('journal.list', { filter: { kind: 'buchung' }, seite: 1, pro: 1 }).then((p) => (ebBuchungen = p.gefiltert), () => {})
    query('chart_of_accounts.get', {}).then((p) => (ebKonten = p.klassen.flatMap((k) => k.konten)), () => {})
    liste<Schemas['Belegzeile']>('beleg.list', { sort: '-eingang_am', seite: 1, pro: 100 }).then((p) => (ebBelege = p.rows), () => {})
  })
  const ebSumme = (s_: 'soll' | 'haben') => ebZeilen.filter((z) => z.seite === s_).reduce((a, z) => a + (cent(z.betrag) ?? 0), 0)
  const ebDifferenz = $derived(ebSumme('soll') - ebSumme('haben'))
  const ebBuchen = (ev: SubmitEvent) => {
    ev.preventDefault()
    tun(async () => {
      let beleg_id = ebBeleg
      const f = ebDatei?.[0]
      if (f) beleg_id = (await command('beleg.deliver', { pages: [(await hochladen(f)).hash], channel: 'app' }, { idempotencyKey: crypto.randomUUID() })).beleg_id
      await command('eroeffnungsbilanz.post', { stichtag: ebTag, beleg_id, rows: ebZeilen.map((z) => ({ konto: z.konto.split(' ')[0], side: z.seite === 'soll' ? ('debit' as const) : ('credit' as const), amount: dezimal(cent(z.betrag) ?? 0) })) })
      query('opening_balance_sheet.get', { form: ebForm }).then((r) => (eb = r), () => (eb = null))
    }, t('toast.gebucht'))
  }

  // ---------- Dauerfristverlängerung ----------
  let dfv = $state<Dfv | null>(null)
  let dfvJahr = $state(jahr)
  let erwartet = $state('')
  let geprueft = $state(false)
  let ticket = $state('')
  let externAm = $state(heute())
  let externKz38 = $state('')
  let externAuf = $state(false)
  let blatt = $state<[string, string][] | null>(null)
  const eingaben = () => (erwartet.trim() ? { erwartete_vorauszahlungen: typedNumber(erwartet) } : {})
  $effect(() => {
    void neu
    if (teil !== 'antraege' || id !== 'dfv') return
    error = null
    query('dauerfristverlaengerung.get', { year: dfvJahr, eingaben: eingaben() }).then((r) => (dfv = r), (e) => ((dfv = null), (error = e)))
  })
</script>

{#snippet einreichungAnsicht(e: Schemas['Einreichung'], name: string, felder = true)}
    <Naechster text={e.next_step} />
    {#if felder}<ul class="rows" data-testid="antrag-felder">{#each e.content.felder as [l, v] (l)}<li><span>{l}</span><span>{v}</span></li>{/each}</ul>{/if}
    {#if e.content.text}<blockquote class="beschluss">{e.content.text}</blockquote>
      <p class="actions left"><button type="button" class="btn" onclick={() => navigator.clipboard?.writeText(e.content.text ?? '').then(() => toast(t('vw.aus.kopieren')))}>{t('vw.aus.kopieren')}</button></p>{/if}
    {#each hinweise as h}<p class="note">{h}</p>{/each}
    {#if e.state === 'vorbereitet'}
      <form class="inline-form" onsubmit={(ev) => (ev.preventDefault(), tun(() => command('submission.release', { id: e.id, hash: e.hash, checked: anGeprueft }), t('toast.gespeichert')))}>
        <label class="check"><input type="checkbox" bind:checked={anGeprueft} required /> <span>{t('vw.dfv.geprueft')}</span></label>
        <button class="btn primary" disabled={busy}>{t('vw.dfv.freigeben')}</button>
      </form>
    {:else if e.state === 'freigegeben'}
      <details><summary>{t('vw.dfv.eintragen')}</summary><p class="quiet">{t('vw.an.weg', { name })}</p></details>
      <form class="inline-form" onsubmit={(ev) => (ev.preventDefault(), tun(() => command('submission.mark_as_submitted', { id: e.id, ...ein }), t('toast.gespeichert')))}>
        <label class="field"><span>{t('vw.an.eingereicht')}</span><input type="date" bind:value={ein.am} required /></label>
        <label class="field"><span>{t('vw.dfv.ticket')}</span><input bind:value={ein.referenz} required /></label>
        <button class="btn primary" disabled={busy}>{t('aktion.speichern')}</button>
      </form>
    {:else if e.state === 'eingereicht'}
      <form class="inline-form" onsubmit={(ev) => (ev.preventDefault(), tun(() => command('submission.record_answer', { id: e.id, result: antw.ergebnis, am: antw.am, ...(antw.gewaehrter_tag ? { gewaehrter_tag: antw.gewaehrter_tag } : {}) }), t('toast.gespeichert')))}>
        <label class="field"><span>{t('vw.an.antwort')}</span><select bind:value={antw.ergebnis}><option value="bewilligt">{t('vw.an.bewilligt')}</option><option value="abgelehnt">{t('vw.an.abgelehnt')}</option></select></label>
        <label class="field"><span>{t('vw.an.am')}</span><input type="date" bind:value={antw.am} required /></label>
        {#if id === 'frist' && antw.ergebnis === 'bewilligt'}<label class="field"><span>{t('vw.an.gewaehrt')}</span><input type="date" bind:value={antw.gewaehrter_tag} required /></label>{/if}
        <button class="btn primary" disabled={busy}>{t('aktion.speichern')}</button>
      </form>
    {:else}
      <p class="quiet">{t(e.state === 'bewilligt' ? 'vw.an.bewilligt' : 'vw.an.abgelehnt')}</p>
    {/if}
{/snippet}

<section>
  {#if teil}
    {@const woher = quer('#/steuern/verwaltung')}
    <p class="crumbs">{#if woher}<a class="back-quer" href={woher.hash}><Icon name="back" size={18} />{woher.name || t('aktion.zurueck')}</a>{/if}<a href="#/steuern/verwaltung">{t('vw.zurueck')}</a></p>
  {/if}
  <Refusal {error} />

  {#if teil === ''}
    <p class="lead">{t('vw.lead')}</p>
    <ul class="rows gruppen">
      {#if gruendung?.in_gruendung}
        <li>
          <div class="was"><a class="strong" href="#/steuern/verwaltung/gruendung">{t('vw.gr.gruendung')}</a><p class="quiet">{t('vw.gruendung.lead')}</p></div>
          <a class="btn primary" href="#/steuern/verwaltung/gruendung">{t('vw.do.gruendung')}</a>
        </li>
      {/if}
      <li>
        <div class="was">
          <span class="punkt" class:attn={offenePost.length > 0}></span><a class="strong" href="#/steuern/verwaltung/post">{t('vw.gr.post')}</a>
          <p class="quiet">{offenePost.length ? t('vw.post.offen', { n: offenePost.length }) : t('vw.post.ruhig')}</p>
        </div>
        <a class="btn" class:primary={offenePost.length > 0} href="#/steuern/verwaltung/post">{t('vw.do.post')}</a>
      </li>
      <li>
        <div class="was">
          <span class="punkt" class:attn={!!offeneZahlungen[0]}></span><a class="strong" href="#/steuern/verwaltung/zahlungen">{t('vw.gr.zahlungen')}</a>
          <p class="quiet">
            {#if offeneZahlungen[0]}{t('vw.zahl.offen', { was: offeneZahlungen[0].name, tag: datum(offeneZahlungen[0].due) })}{:else}{t('vw.zahl.ruhig')}{/if}
          </p>
        </div>
        <a class="btn" href="#/steuern/verwaltung/zahlungen">{t('vw.do.zahlungen')}</a>
      </li>
      <li>
        <div class="was">
          <a class="strong" href="#/steuern/verwaltung/abschluss">{t('vw.gr.abschluss')}</a>
          <p class="quiet">{t('vw.ab.lead')}</p>
        </div>
        <a class="btn" href="#/steuern/verwaltung/abschluss">{t('vw.do.abschluss')}</a>
      </li>
      <li>
        <div class="was">
          <a class="strong" href="#/steuern/verwaltung/ausschuettung">{t('vw.gr.aus')}</a>
          <p class="quiet">{t('vw.aus.lead')}</p>
        </div>
        <a class="btn" href="#/steuern/verwaltung/ausschuettung">{t('vw.do.aus')}</a>
      </li>
      <li>
        <div class="was">
          <a class="strong" href="#/steuern/verwaltung/antraege">{t('vw.an.titel')}</a>
          <p class="quiet">{t('vw.an.lead')}</p>
        </div>
        <a class="btn" href="#/steuern/verwaltung/antraege">{t('vw.do.an')}</a>
      </li>
    </ul>
    {#if kalender}
      <h2 class="titel" id="vw-kalender">{t('vw.kal', { jahr })}</h2>
      {#if kalender.first_fiscal_year_start_question || kalender.first_fiscal_year_start}
        <form class="inline-form" data-testid="erstes-gj" onsubmit={beginnSetzen}>
          {#if kalender.first_fiscal_year_start_question}<p class="note">{kalender.first_fiscal_year_start_question}{#if !kalender.first_fiscal_year_start}{' '}{t('vw.kal.beginn.warum')}{/if}</p>{/if}
          <label class="field"><span>{t('vw.kal.beginn')}</span><input type="date" bind:value={beginn} required /></label>
          <button class="btn" disabled={busy}>{t('aktion.speichern')}</button>
        </form>
      {/if}
      <ul class="rows kal">
        {#each kalender.entries as e (e.id)}
          <li data-testid="pflicht-{e.id}" class:aus={!!e.zurueckgelegt}>
            <div class="was">
              <span class="strong">{e.pflicht}</span>{#if e.voluntary}<span class="quiet">{` · ${t('vw.kal.freiwillig')}`}</span>{/if}
              <p class="quiet">{[e.date ? datum(e.date) : '', e.notice, e.zurueckgelegt ? t('vw.kal.zurueck', { grund: e.zurueckgelegt }) : ''].filter(Boolean).join(' · ')}</p>
              {#if e.question}
                <p class="note" data-testid="frage-{e.id}">{e.question}</p>
                {#if ['kuenstlersozialabgabe', 'oss', 'intrastat'].includes(e.id)}
                <form class="inline-form" onsubmit={(ev) => (ev.preventDefault(), antworten(e.id))}>
                  {#if e.id === 'kuenstlersozialabgabe'}
                    <label class="field"><span>{t('vw.v3.ksa')}</span><select bind:value={ant.kuenstlersozialabgabe_grundlage}><option value=""></option><option value="abs2">{t('vw.v3.ksa.abs2')}</option><option value="abs1">{t('vw.v3.ksa.abs1')}</option></select></label>
                  {:else}
                    {#each [jahr - 1, jahr] as j (j)}
                      {#if e.id === 'oss'}
                        <label class="field"><span>{t('vw.v3.oss', { jahr: j })}</span><input inputmode="decimal" bind:value={ant[`erloese_nichtunternehmer_eu:${j}`]} /></label>
                      {:else if e.id === 'intrastat'}
                        <label class="field"><span>{t('vw.v3.versendung', { jahr: j })}</span><input inputmode="decimal" bind:value={ant[`versendungen_eu:${j}`]} /></label>
                        <label class="field"><span>{t('vw.v3.eingang', { jahr: j })}</span><input inputmode="decimal" bind:value={ant[`eingaenge_eu:${j}`]} /></label>
                      {/if}
                    {/each}
                  {/if}
                  <button class="btn" disabled={busy}>{t('vw.v3.antworten')}</button>
                </form>
                {/if}
              {/if}
              {#if (e.id === 'rentenversicherung' || e.id === 'kuenstlersozialkasse') && (e.question || svAuf === e.id)}
                <form class="inline-form" data-testid="sv-{e.id}" onsubmit={(ev) => (ev.preventDefault(), svAntworten(e.id))}>
                  {#if e.id === 'rentenversicherung'}
                    <fieldset class="field"><legend>{t('vw.sv.gruppen')}</legend>
                      {#each GRUPPEN as g (g)}<label><input type="checkbox" value={g} bind:group={sv.gruppen} /> {t(`vw.sv.g.${g}` as Key)}</label>{/each}
                      <span class="quiet">{t('vw.sv.keine')}</span>
                    </fieldset>
                    <label><input type="checkbox" bind:checked={sv.an} /> <span use:tip={t('vw.sv.an.tip')}>{t('vw.sv.an')}</span></label>
                    <label class="field"><span>{t('vw.sv.seit')}</span><input type="date" bind:value={sv.seit} /></label>
                    <label><input type="checkbox" bind:checked={sv.status} /> {t('vw.sv.status')}</label>
                  {:else}
                    <label class="field"><span>{t('vw.sv.ksk.seit')}</span><input type="date" bind:value={sv.kseit} /></label>
                    <label class="field"><span>{t('vw.sv.ksk.einkommen', { jahr })}</span><input inputmode="decimal" bind:value={sv.eink} /></label>
                    <label class="field"><span>{t('vw.sv.ksk.versichert')}</span><select bind:value={sv.ksk}><option value=""></option><option value="true">{t('vw.g2.fb.ja')}</option><option value="false">{t('vw.g2.fb.nein')}</option></select></label>
                  {/if}
                  <button class="btn" disabled={busy}>{t('vw.v3.antworten')}</button>
                </form>
              {:else if e.id === 'rentenversicherung' || e.id === 'kuenstlersozialkasse'}
                <button type="button" class="link-btn quiet" onclick={() => (svAuf = e.id)}>{t('vw.sv.aendern')}</button>
              {/if}
              {#if KB_THEMA[e.id] && kbUrl(KB_THEMA[e.id])}<p class="small"><Quelle kb={KB_THEMA[e.id]} /></p>{/if}
              {#if grundFuer === e.id}
                <form class="inline-form" onsubmit={(ev) => (ev.preventDefault(), zuruecklegen(e.id))}>
                  <label class="field"><span>{t('vw.kal.grund')}</span><input bind:value={grund} required /></label>
                  <button class="btn" disabled={busy}>{t('aktion.speichern')}</button>
                </form>
              {/if}
            </div>
            <div class="tun">
              {#if e.verweis}<a class="btn" href={e.verweis}>{t('vw.kal.oeffnen')}</a>
              {:else if e.zurueckgelegt && e.trifft_zu}<button type="button" class="btn" disabled={busy} onclick={() => aufnehmen(e.id)}>{t('vw.kal.wieder')}</button>
              {:else if !e.zurueckgelegt && grundFuer !== e.id}<button type="button" class="link-btn quiet" onclick={() => ((grundFuer = e.id), (grund = ''))}>{t('vw.kal.nicht')}</button>{/if}
            </div>
          </li>
        {:else}
          <li><span class="quiet">{t('vw.kal.leer')}</span></li>
        {/each}
      </ul>
    {/if}
  {:else if teil === 'ausschuettung' && !id}
    <h2 class="titel">{t('vw.aus.titel', { jahr: jahr - 1 })}</h2>
    <p class="lead">{t('vw.aus.lead')}</p>
    {#if rahmen}
      {@const r = rahmen}
      <Naechster text={r.next_step} />
      <ul class="rows" data-testid="aus-rahmen">
        <li><span>{t('vw.aus.jue')}</span><span class="amount">{geld(r.jahresueberschuss)}</span></li>
        <li><span>{t('vw.aus.gv')}</span><span class="amount">{geld(r.gewinnvortrag)}</span></li>
        {#if Number(r.verlustvortrag)}<li><span>{t('vw.aus.vv')}</span><span class="amount">{geld(r.verlustvortrag)}</span></li>{/if}
        {#if Number(r.einstellung_gesetzliche_ruecklage)}<li data-testid="aus-ruecklage"><span use:tip={t('vw.aus.rl.tip')}>{t('vw.aus.rl')}</span><span class="amount">−{geld(r.einstellung_gesetzliche_ruecklage)}</span></li>{/if}
        <li><span class="strong">{t('vw.aus.verf')}</span><span class="amount strong">{geld(r.available)}</span></li>
        <li><span>{t('vw.aus.ek')} · {t('vw.aus.sk')}</span><span class="amount">{geld(r.eigenkapital)} · {geld(r.stammkapital)}</span></li>
        <li><span>{t('vw.aus.frist')}</span><span>{datum(r.frist_des_beschlusses)}</span></li>
        <li><span>{t('vw.aus.bank')} · {t('vw.aus.steuern')}</span><span class="amount">{geld(r.bankguthaben)} · {geld(r.steuern_offen)}</span></li>
      </ul>
      <ul class="hinweise">{#each r.questions as f}<li class="quiet">{f}</li>{/each}</ul>
      <form class="inline-form" onsubmit={beschliessen}>
        <label class="field"><span>{t('vw.aus.betrag')}</span><input inputmode="decimal" bind:value={aus.betrag} required /></label>
        <label class="field"><span>{t('vw.aus.am')}</span><input type="date" bind:value={aus.beschluss_am} required /></label>
        <label class="field"><span use:tip={t('vw.aus.tag.tip')}>{t('vw.aus.tag')}</span><input type="date" bind:value={aus.auszahlungstag} /></label>
        {#each ges as g, n (n)}
          <label class="field"><span>{t('vw.aus.ges')} {ges.length > 1 ? n + 1 : ''}</span><input bind:value={g.name} required /></label>
          <label class="field"><span>{t('vw.aus.anteil')}</span><input inputmode="decimal" bind:value={g.anteil_prozent} required /></label>
        {/each}
        <button type="button" class="link-btn quiet" onclick={() => ges.push({ name: '', anteil_prozent: '' })}>+ {t('vw.aus.ges')}</button>
        <button class="btn primary" disabled={busy}>{t('vw.aus.vorbereiten')}</button>
      </form>
    {/if}
  {:else if teil === 'ausschuettung' && id}
    {#if beschluss}
      {@const b = beschluss}
      <h2 class="titel">{t('vw.aus.titel', { jahr: b.geschaeftsjahr })}</h2>
      <Naechster text={b.next_step} />
      <ul class="rows">
        <li><span>{t('vw.aus.betrag')}</span><span class="amount">{geld(b.amount)}</span></li>
        <li><span>{t('vw.aus.zufluss')}</span><span>{datum(b.zufluss)}</span></li>
        {#each b.je_gesellschafter as [n, x] (n)}<li><span>{n}</span><span class="amount">{geld(x)}</span></li>{/each}
      </ul>
      <h3 class="titel">{t('vw.aus.text')}</h3>
      <blockquote class="beschluss" data-testid="beschluss-text">{b.text}</blockquote>
      <p class="actions left">
        <button type="button" class="btn" onclick={() => navigator.clipboard?.writeText(b.text).then(() => toast(t('vw.aus.kopieren')))}>{t('vw.aus.kopieren')}</button>
        <button type="button" class="btn" onclick={() => print()}>{t('vw.aus.drucken')}</button>
      </p>
      {#if !b.beleg_id}
        <form class="inline-form" onsubmit={unterschreiben}>
          <label class="field"><span>{t('vw.aus.am')}</span><input type="date" bind:value={signiertAm} required /></label>
          <label class="field"><span>{t('vw.aus.datei')}</span><input type="file" accept="application/pdf,image/*" required onchange={(e) => (signiert = e.currentTarget.files?.[0] ?? null)} /></label>
          <button class="btn primary" disabled={busy}>{t('vw.aus.unterschrieben')}</button>
        </form>
      {:else if !b.posted}
        <p class="quiet">{t('vw.aus.unterschrieben')} · {datum(b.unterschrieben_am)}</p>
        <div class="inline-form">
          {#if konten.length > 1}<label class="field"><span>{t('vw.aus.konto')}</span><select bind:value={konto}>{#each konten as k (k.bank_account_id)}<option value={k.bank_account_id}>{k.name}</option>{/each}</select></label>{/if}
          <button type="button" class="btn primary" disabled={busy || !konto} onclick={ausBuchen}>{t('vw.aus.buchen')}</button>
        </div>
      {/if}
    {/if}
  {:else if teil === 'abschluss'}
    <h2 class="titel">{t('vw.gr.abschluss')}</h2>
    <p class="lead">{t('vw.ab2.lead')}</p>
    <p class="actions left"><a class="btn" href="#/steuern/jahresabschluss">{t('vw.ab2.mappe')}</a></p>
    <h3 class="titel">{t('vw.ab2.ges')}</h3>
    {#if stand}
      {#if stand.gesellschafter.length}
        <ul class="rows" data-testid="gesellschafter">
          {#each stand.gesellschafter as g (g.id)}
            <li><div class="was"><span class="strong">{g.name}</span><p class="quiet">{t(`vw.ab2.art.${g.kind}` as Key)} · {t('vw.ab2.ab')} {datum(g.valid_from)}</p>{#if g.shares?.length}<p class="quiet" data-testid="anteile">{g.shares.map((x, n) => t('vw.ab2.nr', { nr: x.number, betrag: geld(x.nominal), p: g.share_percent[n] })).join(' · ')}</p>{/if}</div><span class="amount">{geld(g.geschaeftsanteil)} · {g.percent} %</span></li>
          {/each}
        </ul>
        <p class="quiet">{t('vw.ab2.stammkapital', { a: geld(stand.stammkapital), b: geld(stand.kontosaldo) })}</p>
      {:else}
        <p class="quiet">{t('vw.ab2.ges.leer')}</p>
      {/if}
      <details><summary>{t('vw.ab2.erfassen')}</summary>
        <form class="inline-form" onsubmit={gesErfassen}>
          <label class="field"><span>{t('vw.ab2.name')}</span><input bind:value={gf.name} required /></label>
          <label class="field"><span>{t('vw.ab2.art')}</span><select bind:value={gf.kind}><option value="natuerliche_person">{t('vw.ab2.art.natuerliche_person')}</option><option value="kapitalgesellschaft">{t('vw.ab2.art.kapitalgesellschaft')}</option></select></label>
          {#each gf.shares as x, n (n)}
            <label class="field"><span>{t('vw.ab2.nummer')}</span><input inputmode="numeric" bind:value={x.number} required /></label>
            <label class="field"><span>{t('vw.ab2.anteil')}</span><input inputmode="decimal" bind:value={x.nominal} required={n === 0} /></label>
          {/each}
          <button type="button" class="link-btn quiet" onclick={() => gf.shares.push({ number: String(Math.max(0, ...gf.shares.map((x) => Number(x.number) || 0)) + 1), nominal: '' })}>+ {t('vw.ab2.anteil')}</button>
          <label class="field"><span>{t('vw.ab2.ab')}</span><input type="date" bind:value={gf.valid_from} required /></label>
          {#if gf.kind === 'natuerliche_person'}
            <label class="field"><span>{t('vw.ab2.wohnort')}</span><input bind:value={gf.wohnort} /></label>
            <label class="field"><span>{t('vw.ab2.staat')}</span><input bind:value={gf.staatsangehoerigkeiten} /></label>
          {/if}
          <button class="btn primary" disabled={busy}>{t('aktion.speichern')}</button>
        </form>
      </details>
      <h3 class="titel">{t('vw.ab2.tr')}</h3>
      {@const tr = stand.transparenzregister}
      {#if tr.erinnerung}<Naechster text={tr.erinnerung} />{/if}
      {#if tr.gesellschafterliste}
        <p class="note" data-testid="gesellschafterliste">{tr.gesellschafterliste}</p>
        <form class="inline-form" onsubmit={listeFesthalten}>
          <label class="field"><span>{t('vw.ab2.liste.am')}</span><input type="date" bind:value={listeAm} max={heute()} required /></label>
          <button class="btn" disabled={busy}>{t('vw.ab2.liste.festhalten')}</button>
        </form>
      {/if}
      {#if tr.gesellschafterliste_filed_on}<p class="quiet">{t('vw.ab2.liste.letzte', { tag: datum(tr.gesellschafterliste_filed_on) })}</p>{/if}
      <ul class="rows" data-testid="transparenzregister">
        {#if tr.wirtschaftlich_berechtigte.length}<li><span>{t('vw.ab2.tr.wer', { namen: tr.wirtschaftlich_berechtigte.join(', ') })}</span></li>{/if}
        <li><span>{tr.letzte_mitteilung ? t('vw.ab2.tr.letzte', { tag: datum(tr.letzte_mitteilung) }) : t('vw.ab2.tr.keine')}</span></li>
      </ul>
      {#if tr.mittelbar}<p class="note">{t('vw.ab2.tr.mittelbar')}</p>{/if}
      {#if tr.fictitious}<p class="note">{t('vw.ab2.tr.fiktiv')}</p>{/if}
      {#if trEinr}{@render einreichungAnsicht(trEinr, 'transparenzregister.de')}
      {:else if tr.erinnerung}<p class="actions left"><button type="button" class="btn primary" disabled={busy} onclick={trMitteilen}>{t('vw.ab2.tr.mitteilen')}</button></p>{/if}
    {/if}
    {#if fest}
      <h3 class="titel">{t('vw.ab2.fest', { jahr: fest.geschaeftsjahr })}</h3>
      {#if fest.einberufung}<p class="note" data-testid="einberufung">{fest.einberufung}</p>{/if}
      <blockquote class="beschluss" data-testid="feststellungsbeschluss">{fest.text}</blockquote>
      <p class="actions left">
        <button type="button" class="btn" onclick={() => navigator.clipboard?.writeText(fest!.text).then(() => toast(t('vw.aus.kopieren')))}>{t('vw.aus.kopieren')}</button>
        <button type="button" class="btn" onclick={() => print()}>{t('vw.aus.drucken')}</button>
      </p>
      <p class="quiet">{fest.notice} {Number(fest.jahresueberschuss) >= 0 ? t('vw.ab2.fest.mit') : ''}</p>
    {/if}
    <h3 class="titel">{t('vw.ab2.andro')}</h3>
    {#each androhungen as a (a.id)}
      <p data-testid="androhung">{a.offengelegt_am ? t('vw.ab2.andro.erledigt', { tag: datum(a.offengelegt_am) }) : t('vw.ab2.andro.zeile', { tag: datum(a.nachfrist_bis), b: geld(a.danach), c: geld(a.nicht) })}</p>
      {#each a.notices as h}<p class="quiet">{h}</p>{/each}
    {/each}
    <details><summary>{t('vw.ab2.andro.erfassen')}</summary>
      <form class="inline-form" onsubmit={androErfassen}>
        <label class="field"><span>{t('vw.ab2.andro.jahr')}</span><input type="number" min="2000" max="2100" bind:value={andro.geschaeftsjahr} required /></label>
        <label class="field"><span>{t('vw.ab2.andro.zugang')}</span><input type="date" bind:value={andro.zugang_am} required /></label>
        <label class="field"><span>{t('vw.ab2.andro.betrag')}</span><input inputmode="decimal" bind:value={andro.betrag} required /></label>
        <button class="btn primary" disabled={busy}>{t('aktion.speichern')}</button>
      </form>
    </details>
  {:else if teil === 'gruendung'}
    <h2 class="titel">{t('vw.gr.gruendung')}</h2>
    <p class="lead">{t('vw.gruendung.lead')}</p>
    {#if gruendung}
      {@const g = gruendung}
      <form class="inline-form" onsubmit={gruendungSetzen}>
        <!-- Beurkundung, Handelsregister and the kind of start are those of a company; an Einzelunternehmen has only its start. -->
        {#each gruendungTage as k}
          <label class="field"><span>{t(`vw.gruendung.${k}` as Key)}</span><input type="date" value={g.tage[k] ?? ''} oninput={(e) => (gt[k] = e.currentTarget.value)} /></label>
        {/each}
        <label class="field"><span>{t('vw.g2.beginn')}</span><select data-testid="gruendung-beginn" value={g.tage.start_kind ?? ''} onchange={(e) => (gt.start_kind = e.currentTarget.value)}><option value="">{t('vw.g2.beginn.offen')}</option>{#each beginnArten as b}<option value={b}>{t(`vw.g2.beginn.${b}` as Key)}</option>{/each}</select></label>
        {#if eun}
          <!-- Whether the person was an Unternehmer before decides the founder rule (vw-gruend-019). -->
          <label class="field"><span>{t('vw.g2.vorher')}</span><select data-testid="gruendung-vorher" value={g.tage.already_unternehmer == null ? '' : String(g.tage.already_unternehmer)} onchange={(e) => (gt.already_unternehmer = e.currentTarget.value)}><option value="">{t('vw.g2.beginn.offen')}</option><option value="false">{t('vw.g2.vorher.nein')}</option><option value="true">{t('vw.g2.vorher.ja')}</option></select></label>
          {#if (gt.already_unternehmer ?? String(g.tage.already_unternehmer)) === 'true' || (gt.start_kind ?? g.tage.start_kind) === 'relocation'}
            <!-- Without a Neugründungsfall the previous year of the whole enterprise decides, its own input (vw-gruend-020). -->
            <label class="field"><span use:tip={t('vw.g2.vorjahr.tip')}>{t('vw.g2.vorjahr')}</span><input inputmode="decimal" data-testid="gruendung-vorjahr" value={g.tage.previous_year_vat ?? ''} oninput={(e) => (gt.previous_year_vat = e.currentTarget.value.replace(/\./g, '').replace(',', '.'))} /></label>
            <label class="field"><span>{t('vw.g2.frueher')}</span><input type="date" data-testid="gruendung-frueher" value={g.tage.earlier_activity_start ?? ''} oninput={(e) => (gt.earlier_activity_start = e.currentTarget.value)} /></label>
          {/if}
        {/if}
        {#if g.in_gruendung}
          <label class="field"><span>{t('vw.g2.gewerbe')}</span><input type="date" value={g.tage.gewerbeanzeige_am ?? ''} oninput={(e) => (gt.gewerbeanzeige_am = e.currentTarget.value)} /></label>
          <label class="field"><span>{t('vw.g2.einstellung')}</span><input type="date" data-testid="gruendung-einstellung" value={g.tage.erste_einstellung ?? ''} oninput={(e) => (gt.erste_einstellung = e.currentTarget.value)} /></label>
          {#if g.voranmeldungszeitraum && !g.voranmeldungszeitraum.proposal && !g.voranmeldungszeitraum.question}
            <label class="field"><span use:tip={t('vw.g2.steuer.tip')}>{t('vw.g2.steuer')}</span><input inputmode="decimal" value={g.tage.voraussichtliche_steuer ?? ''} oninput={(e) => (gt.voraussichtliche_steuer = e.currentTarget.value.replace(/\./g, '').replace(',', '.'))} /></label>
          {/if}
        {/if}
        <button class="btn" class:primary={!g.in_gruendung} disabled={busy}>{t('aktion.speichern')}</button>
      </form>
      {#if g.in_gruendung}
        <ul class="rows" data-testid="gruendung-schritte">
          {#each g.steps as x (x.id)}
            <li class:erledigt={!!x.erledigt_am}>
              <div class="was">
                <span class:strong={!x.erledigt_am}>{x.aufgabe}</span>
                {#if x.notice}<p class="quiet">{x.notice}</p>{/if}
              </div>
              <span>{#if x.erledigt_am}{t('vw.g2.erledigt', { tag: datum(x.erledigt_am) })}{:else if x.spaetestens}{t('vw.ab.bis')} {datum(x.spaetestens)}{:else if x.date}{datum(x.date)}{/if}{#if x.kind && !x.erledigt_am}{x.spaetestens || x.date ? ' · ' : ''}{x.kind}{/if}</span>
            </li>
          {/each}
        </ul>
        <p class="quiet">{g.methode}</p>
        {#if g.voranmeldungszeitraum}
          {@const v = g.voranmeldungszeitraum}
          <h3 class="titel">{t('vw.g2.vaz')} {v.year}</h3>
          <p class="quiet" data-testid="vaz-grund">{v.reason}</p>
          {#if v.bestaetigt}<p>{t('vw.g2.vaz.bestaetigt', { z: vazText(v.bestaetigt) })}</p>{/if}
          {#if v.next_year}<p class="quiet">{t('vw.g2.vaz.folgejahr', { jahr: v.year + 1, z: vazText(v.next_year) })}</p>{/if}
          {#if v.proposal && v.proposal !== v.bestaetigt}
            <p class="actions left"><button type="button" class="btn primary" disabled={busy} onclick={() => vazBestaetigen(v.proposal!)}>{t('vw.g2.vaz.bestaetigen', { z: vazText(v.proposal), tag: datum(g.tage.start) })}</button></p>
          {/if}
        {/if}
        <h3 class="titel">{t('vw.g2.fb')}</h3>
        {#if uebermittelt}
          <p class="quiet" data-testid="fb-weg">{t('vw.g2.fb.lead.eric')}</p>
        {:else}
          <p class="quiet" data-testid="fb-weg">{t('vw.g2.fb.lead')} {t(eun ? 'vw.g2.fb.weg.eun' : 'vw.g2.fb.weg')} <a href={`https://www.elster.de/eportal/formulare-leistungen/alleformulare/${eun ? 'fseeun' : 'fsekapg'}`} target="_blank" rel="noopener">{t('vw.g2.fb.elster')}</a></p>
        {/if}
        <form class="inline-form" onsubmit={fragebogen}>
          <label class="field"><span>{t('vw.g2.fb.taetigkeit')}</span><input bind:value={fbf.taetigkeit} /></label>
          <label class="field"><span use:tip={t('vw.wege.fall')}>{t('vw.g2.fb.umsatz1', { jahr: Number((g.tage.start ?? heute()).slice(0, 4)) })}</span><input inputmode="decimal" bind:value={fbf.umsatz_gruendungsjahr} /></label>
          <label class="field"><span use:tip={t('vw.wege.fall')}>{t('vw.g2.fb.umsatz2', { jahr: Number((g.tage.start ?? heute()).slice(0, 4)) + 1 })}</span><input inputmode="decimal" bind:value={fbf.umsatz_folgejahr} /></label>
          <label class="field"><span use:tip={t('vw.wege.fall')}>{t('vw.g2.fb.zahllast')}</span><input inputmode="decimal" bind:value={fbf.zahllast} /></label>
          <label class="field"><span>{t('vw.g2.fb.arbeitnehmer')}</span><input inputmode="numeric" bind:value={fbf.arbeitnehmer} /></label>
          <label class="field"><span use:tip={t('vw.wege.fall')}>{t('vw.g2.fb.lohnsteuer')}</span><input inputmode="decimal" bind:value={fbf.lohnsteuer} /></label>
          <label class="field"><span>{t('vw.g2.fb.ustid')}</span><select bind:value={fbf.ust_idnr_beantragen}><option value="">{t('vw.g2.fb.offen')}</option><option value="ja">{t('vw.g2.fb.ja')}</option><option value="nein">{t('vw.g2.fb.nein')}</option></select></label>
          <button class="btn primary" disabled={busy}>{t('vw.g2.fb.vorbereiten')}</button>
        </form>
        {#if fb}
          {@const f = fb}
          <p class="quiet">{f.formularname} · {f.version}</p>
          {#each f.abschnitte as a (a.title)}
            <h4 class="titel">{a.title}</h4>
            {#if a.felder.length}<ul class="rows">{#each a.felder as [l, w] (l)}<li><span>{l}</span><span>{w || '–'}</span></li>{/each}</ul>{/if}
          {/each}
          <p class="note">{t('vw.g2.fb.fehlt')} {f.nicht_enthalten.join(', ')}</p>
          <h4 class="titel">{t('vw.g2.fb.wahlen')}</h4>
          {#each f.wahlen as w (w.question)}
            <details data-testid="wahl"><summary>{w.question} · {w.selected ? t('vw.g2.fb.gewaehlt', { w: w.selected }) : t('vw.g2.fb.nicht_gewaehlt')}</summary>
              <ul>{#each w.wege as [weg, folge] (weg)}<li><span class="strong">{weg}</span>: {folge}</li>{/each}</ul>
            </details>
          {/each}
          {#each f.notices as h}<p class="quiet">{h}</p>{/each}
          {@render einreichungAnsicht(f.einreichung, f.formularname, false)}
        {/if}
        <h3 class="titel">{t('vw.fse')}</h3>
        <p class="quiet">{t('vw.fse.lead')}</p>
        <div class="inline-form" data-testid="fse">
          <label class="field"><span>{t('vw.fse.finanzamt')}</span><input inputmode="numeric" maxlength="4" bind:value={fse.finanzamt} /></label>
          <label class="check"><input type="checkbox" bind:checked={fseKeineStnr} /><span>{t('vw.fse.keine_stnr')}</span></label>
          <label class="field"><span use:tip={t('vw.wege.fall')}>{t('vw.fse.gewinn1', { jahr: Number((g.tage.start ?? heute()).slice(0, 4)) })}</span><input inputmode="decimal" bind:value={fse.profit1} /></label>
          <label class="field"><span use:tip={t('vw.wege.fall')}>{t('vw.fse.gewinn2', { jahr: Number((g.tage.start ?? heute()).slice(0, 4)) + 1 })}</span><input inputmode="decimal" bind:value={fse.profit2} /></label>
          <label class="field"><span>{t('vw.fse.ku')}</span><select bind:value={fse.kleinunternehmer}><option value="">{t('vw.g2.fb.offen')}</option>{#each ['applies', 'waived'] as k (k)}<option value={k}>{t(`vw.fse.ku.${k}` as Key)}</option>{/each}</select></label>
          <label class="field"><span>{t('vw.fse.best')}</span><select bind:value={fse.besteuerung}><option value="">{t('vw.g2.fb.offen')}</option>{#each ['soll', 'ist_umsatz', 'ist_befreiung', 'ist_freier_beruf'] as k (k)}<option value={k}>{t(`vw.fse.best.${k}` as Key)}</option>{/each}</select></label>
          <!-- The data set of a Kapitalgesellschaft asks for its Einlage, that of an Einzelunternehmen for the owner's Religion (elsterfse). -->
          {#if !eun}
            <label class="field"><span>{t('vw.fse.einlage')}</span><select bind:value={fse.einlage}><option value="">{t('vw.g2.fb.offen')}</option>{#each ['bar', 'sach'] as k (k)}<option value={k}>{t(`vw.fse.einlage.${k}` as Key)}</option>{/each}</select></label>
            {#if fse.einlage === 'sach'}<label class="field"><span>{t('vw.fse.sacheinlage')}</span><input bind:value={fse.sacheinlage} /></label>{/if}
            <label class="field"><span>{t('vw.fse.eingezahlt')}</span><input inputmode="decimal" bind:value={fse.eingezahlt} /></label>
            <label class="field"><span>{t('vw.fse.treuhand')}</span><select bind:value={fse.treuhand}><option value="">{t('vw.g2.fb.offen')}</option><option value="ja">{t('vw.g2.fb.ja')}</option><option value="nein">{t('vw.g2.fb.nein')}</option></select></label>
          {/if}
          <label class="field"><span>{t('vw.fse.gew')}</span><select bind:value={fse.gewinnermittlung}><option value="">{t('vw.g2.fb.offen')}</option>{#each ['einnahmenueberschussrechnung', 'betriebsvermoegensvergleich'] as k (k)}<option value={k}>{t(`vw.fse.gew.${k}` as Key)}</option>{/each}</select></label>
          {#if eun}<label class="field"><span>{t('vw.fse.religion')}</span><input inputmode="numeric" maxlength="2" bind:value={fse.religion} /></label>{/if}
        </div>
        <h4 class="titel">{t('vw.fse.personen')}</h4>
        {#each fsePersonen as pe, i (i)}
          <div class="inline-form" data-testid="fse-person">
            <label class="field"><span>{t('vw.fse.vorname')}</span><input bind:value={pe.first_name} /></label>
            <label class="field"><span>{t('vw.fse.nachname')}</span><input bind:value={pe.last_name} /></label>
            <label class="field"><span>{t('vw.fse.geb')}</span><input type="date" bind:value={pe.date_of_birth} /></label>
            <label class="field"><span>{t('vw.fse.strasse')}</span><input bind:value={pe.street} /></label>
            <label class="field"><span>{t('vw.fse.plz')}</span><input inputmode="numeric" bind:value={pe.postcode} /></label>
            <label class="field"><span>{t('vw.fse.ort')}</span><input bind:value={pe.city} /></label>
          </div>
        {/each}
        <p class="actions left">
          <button type="button" class="btn" onclick={() => fsePersonen.push({ first_name: '', last_name: '', date_of_birth: '', street: '', postcode: '', city: '' })}>{t('vw.fse.person_neu')}</button>
          <button type="button" class="btn primary" data-testid="fse-erstellen" disabled={busy} onclick={fseDatei}>{t('vw.fse.erstellen')}</button>
        </p>
        {#if fseError}<Refusal error={fseError} />{/if}
        {#if fseErgebnis}
          {#if fseErgebnis.questions.length}
            <p class="note">{t('vw.fse.fragen')}</p>
            <ul class="rows" data-testid="fse-fragen">{#each fseErgebnis.questions as q, i (i)}<li><span>{q.question}</span></li>{/each}</ul>
          {:else if fseErgebnis.file_name}
            <p class="quiet" data-testid="fse-fertig">{t('vw.fse.fertig', { name: fseErgebnis.file_name, sha: (fseErgebnis.sha256 ?? '').slice(0, 12) })}</p>
          {/if}
        {/if}
        <p class="actions left"><button type="button" class="btn" disabled={busy} onclick={() => tun(() => command('formation.complete', {}), t('toast.gespeichert'))}>{t('vw.gruendung.fertig')}</button></p>
      {/if}
      {#if eb || ebPflicht}<h3 class="titel">{t('vw.eb')}</h3>{/if}
      {#if eb}
        {@const b = eb}
        <p class="quiet" data-testid="eb-weg">{t(uebermittelt ? 'vw.eb.lead.eric' : 'vw.eb.lead', { tag: datum(b.stichtag) })}</p>
        <div class="inline-form">
          <label class="field"><span>{t('vw.eb.form')}</span><select bind:value={ebForm}><option value="klein">{t('vw.eb.form.klein')}</option><option value="kleinst">{t('vw.eb.form.kleinst')}</option></select></label>
        </div>
        <div class="eb-seiten" data-testid="eroeffnungsbilanz">
          <div><Baum eng knoten={b.aktiva.map(ebBaum)} cols={[datum(b.stichtag)]} bind:auf={ebAuf} titel={t('au.aktiva')} kontoHref={ebKonto} fuss={{ label: t('au.summe_aktiva'), wert: b.summe_aktiva, vergleich: b.summe_aktiva_vergleich }} /></div>
          <div><Baum eng knoten={b.passiva.map(ebBaum)} cols={[datum(b.stichtag)]} bind:auf={ebAuf} titel={t('au.passiva')} kontoHref={ebKonto} fuss={{ label: t('au.summe_passiva'), wert: b.summe_passiva, vergleich: b.summe_passiva_vergleich }} /></div>
        </div>
        <p class="actions left">
          <a class="btn primary" data-testid="eb-meldung" href={`#/steuern/eroeffnungsbilanz-${b.stichtag.slice(0, 4)}`}>{t('vw.eb.meldung')}</a>
          <button type="button" class="btn" disabled={busy} data-testid="eb-pdf" onclick={ebPdf}>{t('vw.eb.pdf')}</button>
          <button type="button" class="btn" disabled={busy} data-testid="eb-xbrl" title={t('vw.eb.xbrl.tip')} onclick={ebXbrl}>{t('vw.eb.xbrl')}</button>
        </p>
        <Refusal error={ebError} id="eb-fehler" />
      {:else if ebPflicht}
        <p class="quiet" data-testid="eroeffnungsbilanz-keine">{t('vw.eb.keine')}{#if ebNeu}{' '}{t('vw.eb.neu.lead')}{/if}</p>
        {#if ebNeu}
        <form onsubmit={ebBuchen} data-testid="eb-form">
          <div class="inline-form">
            <label class="field"><span use:tip={t('vw.eb.neu.tag.tip')}>{t('vw.eb.neu.tag')}</span><input type="date" bind:value={ebTag} required /></label>
            <label class="field"><span>{t('vw.eb.neu.beleg')}</span>
              <select bind:value={ebBeleg} disabled={!!ebDatei?.length} required={!ebDatei?.length}>
                <option value="">{t('manuell.beleg.waehlen')}</option>
                {#each ebBelege as b (b.beleg_id)}<option value={b.beleg_id}>{t('beleg.nummer', { n: b.number })}{b.issuer ? ` · ${b.issuer}` : ''}</option>{/each}
              </select>
            </label>
            <label class="field"><span>{t('vw.eb.neu.datei')}</span><input type="file" accept="application/pdf,image/*" bind:files={ebDatei} /></label>
          </div>
          <datalist id="eb-konten">{#each ebKonten as k (k.number)}<option value={`${k.number} ${k.name}`}></option>{/each}</datalist>
          {#each ebZeilen as z, i (i)}
            <p class="quiet small eb-zeile">{t('vw.eb.neu.zeile', { n: i + 1 })}</p>
            <div class="inline-form">
              <label class="field"><span>{t('journal.konto')}</span><input list="eb-konten" bind:value={z.konto} required /></label>
              <label class="field"><span>{t('manuell.seite')}</span><select bind:value={z.seite}><option value="soll">{t('journal.soll')}</option><option value="haben">{t('journal.haben')}</option></select></label>
              <label class="field"><span>{t('manuell.betrag')}</span><input inputmode="decimal" bind:value={z.betrag} required /></label>
              {#if ebZeilen.length > 2}<button type="button" class="link-btn quiet" onclick={() => ebZeilen.splice(i, 1)}>{t('erfassen.zeile.entfernen', { n: i + 1 })}</button>{/if}
            </div>
          {/each}
          <p><button type="button" class="link-btn" onclick={() => ebZeilen.push({ konto: '', seite: ebDifferenz > 0 ? 'haben' : 'soll', betrag: '' })}>{t('manuell.zeile_hinzu')}</button></p>
          <p class="quiet">{t('journal.soll')} {geld(ebSumme('soll'))} · {t('journal.haben')} {geld(ebSumme('haben'))}</p>
          {#if ebDifferenz !== 0}<p class="note" role="status">{t('manuell.differenz', { betrag: geld(Math.abs(ebDifferenz)), seite: ebDifferenz > 0 ? t('journal.haben') : t('journal.soll') })}</p>{/if}
          <p class="actions left"><button class="btn primary" disabled={busy || ebDifferenz !== 0 || ebSumme('soll') === 0}>{t('vw.eb.neu.buchen')}</button></p>
        </form>
        {/if}
      {/if}
    {/if}
  {:else if teil === 'post' && !id}
    <h2 class="titel">{t('vw.post.titel')}</h2>
    <div
      class="drop"
      class:ziehen
      role="region"
      aria-label={t('vw.post.drop')}
      ondragover={(e) => (e.preventDefault(), (ziehen = true))}
      ondragleave={() => (ziehen = false)}
      ondrop={(e) => {
        e.preventDefault()
        ziehen = false
        ablegen(e.dataTransfer?.files)
      }}
    >
      <Icon name="hochladen" size={28} />
      <p>{t('vw.post.drop')}</p>
      <button type="button" class="btn" disabled={busy} onclick={() => bDatei?.click()}>{t('imp.datei')}</button>
      <p class="quiet small">{t('vw.post.drop.formate')}</p>
    </div>
    <input bind:this={bDatei} hidden type="file" multiple accept="application/pdf,image/*" data-testid="bescheid-datei" onchange={(e) => (ablegen(e.currentTarget.files), (e.currentTarget.value = ''))} />
    {#if gelesen?.reading}
      {@const g = gelesen.reading}
      <form class="inline-form vorschlag" data-testid="bescheid-vorschlag" onsubmit={uebernehmen}>
        <p class="zuordnung">
          {#if wahl}<span class="status an">{t('vw.post.vorschlag')}</span> <span data-testid="vorschlag-meldung">{zuText(wahl)}</span>{:else}<span class="status attn">{t('vw.post.keine')}</span>{/if}
        </p>
        {#if anders || !wahl}
          <label class="field"><span>{t('vw.post.meldung')}</span>
            <select value={wahl?.meldung ?? ''} onchange={(e) => (wahl = gelesen?.filed.find((f) => f.meldung === e.currentTarget.value) ?? null)} required>
              <option value="" disabled>{t('vw.post.anders')}</option>
              {#each gelesen.filed as f (f.meldung)}<option value={f.meldung}>{zuText(f)}</option>{/each}
            </select>
          </label>
        {/if}
        <label class="field"><span>{t('vw.post.datum')}{#if g.date && lz.datum === g.date.value}{' '}<span class="quiet">· {t('vw.post.gelesen')}</span>{/if}</span><input type="date" bind:value={lz.datum} required /></label>
        <label class="field"><span>{t('vw.post.art')}</span>
          <select bind:value={lz.art}>{#each ['jahresbescheid', 'vorauszahlungsbescheid', 'geaendert', 'zinsbescheid'] as x}<option value={x}>{t(`vw.art.${x}` as Key)}</option>{/each}</select>
        </label>
        <label class="field"><span>{t('vw.post.weg')}</span>
          <select bind:value={lz.weg}>{#each ['post', 'elektronisch', 'datenabruf'] as x}<option value={x}>{t(`vw.weg.${x}` as Key)}</option>{/each}</select>
        </label>
        {#if g.steuernummer}<p class="quiet">{t('vw.post.stnr')} <span class="mono">{g.steuernummer.value}</span> · {t('vw.post.gelesen')}</p>{/if}
        {#each g.rows ?? [] as z (z.key)}
          <label class="field"><span>{gelesen.row_names[z.key] ?? z.key}{#if lz.rows[z.key] === shownNumber(z.amount.value)}{' '}<span class="quiet">· {t('vw.post.gelesen')}</span>{/if}</span><input inputmode="decimal" bind:value={lz.rows[z.key]} /></label>
        {/each}
        <p class="actions left">
          <button class="btn primary" disabled={busy || !wahl}>{t('vw.passt')}</button>
          {#if wahl && !anders}<button type="button" class="link-btn" onclick={() => (anders = true)}>{t('vw.post.anders')}</button>{/if}
        </p>
      </form>
    {/if}
    <p><button type="button" class="btn primary" aria-expanded={formAuf} onclick={() => (formAuf = !formAuf)}>{t('vw.post.erfassen')}</button></p>
    {#if formAuf}
      <form class="inline-form" onsubmit={erfassen}>
        {#if belegId}<p class="quiet" data-testid="bescheid-dokument">{t('vw.post.dokument')} · {t('vw.post.dokument.da', { n: belegSeiten })}</p>{/if}
        <label class="field"><span>{t('vw.post.steuerart')}</span>
          <select bind:value={form.steuerart}>{#each ['koerperschaftsteuer', 'gewerbesteuer', 'umsatzsteuer'] as x}<option value={x}>{st(x)}</option>{/each}</select>
        </label>
        <label class="field"><span>{t('vw.post.jahr')}</span><input type="number" min="2000" max="2100" bind:value={form.jahr} required /></label>
        <label class="field"><span>{t('vw.post.art')}</span>
          <select bind:value={form.art}>{#each ['jahresbescheid', 'vorauszahlungsbescheid', 'geaendert', 'zinsbescheid'] as x}<option value={x}>{t(`vw.art.${x}` as Key)}</option>{/each}</select>
        </label>
        <label class="field"><span>{t('vw.post.datum')}</span><input type="date" bind:value={form.datum} required /></label>
        <label class="field"><span>{t('vw.post.weg')}</span>
          <select bind:value={form.bekanntgabeweg}>{#each ['post', 'elektronisch', 'datenabruf'] as x}<option value={x}>{t(`vw.weg.${x}` as Key)}</option>{/each}</select>
        </label>
        <button class="btn primary" disabled={busy}>{t('aktion.speichern')}</button>
      </form>
    {/if}
    {#if bescheide.length}
      <ul class="rows">
        {#each bescheide as b (b.id)}
          <li data-testid="bescheid-{b.id}">
            <div class="was">
              <a class="strong" href={`#/steuern/verwaltung/post/${b.id}`}>{st(b.steuerart)} {b.year} · {t(`vw.art.${b.kind}` as Key)}</a>
              <p class="quiet">{datum(b.date)}{#if b.frist_bis && !b.bestaetigt}{' · '}{t('vw.frist', { tag: datum(b.frist_bis) })}{/if}</p>
            </div>
            <span class="status" class:an={b.bestaetigt}>{b.bestaetigt ? t('vw.bestaetigt') : b.next_step}</span>
          </li>
        {/each}
      </ul>
    {:else}
      <p class="quiet">{t('vw.post.leer')}</p>
    {/if}
  {:else if teil === 'post' && bescheid && s[4] === 'einspruch'}
    <h2 class="titel">{t('vw.einspruch')} · {st(bescheid.steuerart)} {bescheid.year}</h2>
    {#if bescheid.einspruchsfrist}<p>{t('vw.frist', { tag: datum(bescheid.einspruchsfrist.fristende) })}</p>{/if}
    {#if einspruch}
      {#if einspruch.state === 'vorbereitet'}
        <form class="inline-form block" onsubmit={einspruchSpeichern}>
          {#each OFFEN as k}<label class="field"><span use:tip={t('vw.wege.fall')}>{k}</span><textarea rows="3" bind:value={ergaenzt[k]}></textarea></label>{/each}
          <button class="btn" disabled={busy}>{t('aktion.speichern')}</button>
        </form>
      {/if}
      {@render einreichungAnsicht(einspruch, t('vw.einspruch.formular'))}
    {/if}
  {:else if teil === 'post' && bescheid}
    {@const b = bescheid}
    <h2 class="titel">{st(b.steuerart)} {b.year} · {t(`vw.art.${b.kind}` as Key)}</h2>
    {#if !b.bestaetigt}<Naechster text={b.next_step} />{/if}
    {#if b.einspruchsfrist}
      <p>{t('vw.kette', { a: datum(b.einspruchsfrist.aufgabe), b: datum(b.einspruchsfrist.bekanntgabe), c: datum(b.einspruchsfrist.fristende) })}</p>
    {:else if b.frist_bis}
      <p>{t('vw.frist', { tag: datum(b.frist_bis) })}</p>
    {/if}
    {#if b.angaben.vorbehalt_der_nachpruefung || b.angaben.vorlaeufig}
      <p data-testid="nebenbestimmungen">{t('vw.neben', { liste: [...(b.angaben.vorbehalt_der_nachpruefung ? [t('vw.neben.vorbehalt')] : []), ...(b.angaben.vorlaeufig ? [t('vw.neben.vorlaeufig', { umfang: b.angaben.vorlaeufig })] : [])].join(', ') })}</p>
    {/if}
    <h3>{t('vw.vergleich')}</h3>
    {#if b.verglichen.length}
      <p class="quiet" data-testid="herkunft">{t(`vw.v2.herkunft.${b.erklaert_herkunft}` as Key)}{#if b.erklaert_meldung}{' · '}{b.erklaert_meldung}{/if}</p>
      <div class="table">
        <table aria-label={t('vw.vergleich')}>
          <thead><tr><th scope="col"></th><th scope="col" class="num">{t('vw.erklaert')}</th><th scope="col" class="num">{t('vw.bescheid')}</th><th scope="col" class="num">{t('vw.abweichung')}</th></tr></thead>
          <tbody>
            {#each b.verglichen as z (z.name)}
              <tr><td class="first">{z.name}{#if z.folgt_aus.length}<br /><span class="quiet">{t('vw.v2.folgt', { z: z.folgt_aus.join(', ') })}</span>{/if}</td><td class="num" data-label={t('vw.erklaert')}>{geld(z.erklaert)}</td><td class="num" data-label={t('vw.bescheid')}>{geld(z.bescheid)}</td><td class="num" data-label={t('vw.abweichung')}>{Number(z.deviation) ? geld(z.deviation) : '–'}</td></tr>
            {/each}
          </tbody>
        </table>
      </div>
      {#if !b.deviations.length}<p class="quiet">{t('vw.keine_abweichung')}</p>{/if}
    {:else}
      <p class="quiet">{t('vw.vergleich.leer')}</p>
    {/if}
    {#if b.payments.length}
      <ul class="rows">{#each b.payments as z (z.name + z.due)}<li><span>{z.name}</span><span>{geld(z.amount)}{#if z.due}{' · '}{datum(z.due)}{/if}</span></li>{/each}</ul>
    {/if}
    <details><summary>{t('vw.wege')}</summary><ul>{#each b.wege as w}<li>{w}</li>{/each}</ul><p class="quiet">{t('vw.wege.fall')}</p></details>
    <p class="actions left">
      {#if !b.bestaetigt && !b.einspruch_id}<button class="btn primary" disabled={busy} onclick={() => tun(() => command('bescheid.confirm', { id: b.id }), t('toast.gespeichert'))}>{t('vw.passt')}</button>{/if}
      {#if b.einspruch_id}<a class="btn primary" href={`#/steuern/verwaltung/post/${b.id}/einspruch`}>{t('vw.einspruch.oeffnen')}</a>{:else}<button class="btn" disabled={busy} onclick={() => tun(async () => { await command('einspruch.prepare', { bescheid_id: b.id }); location.hash = `#/steuern/verwaltung/post/${b.id}/einspruch` }, t('vw.einspruch.da'))}>{t('vw.einspruch')}</button>{/if}
    </p>
  {:else if teil === 'zahlungen'}
    <h2 class="titel">{t('vw.zahlungen.titel')} {jahr}</h2>
    <nav class="tabs" use:reiter aria-label={t('vw.zahlungen.titel')}>
      {#each ['offen', 'bezahlt', 'alle'] as f}<a href={'#/steuern/verwaltung/zahlungen?f.zustand=' + f} aria-current={filter === f ? 'page' : undefined} onclick={(e) => (e.preventDefault(), setQuery({ 'f.zustand': f }))}>{t(`vw.f.${f}` as Key)}</a>{/each}
    </nav>
    {#if zahlZeilen.length}
      <ul class="rows">
        {#each zahlZeilen as z (z.schluessel)}
          <li data-testid="zahlung-{z.schluessel}">
            <div class="was">
              <span class="strong">{z.name}</span>
              <p class="quiet">{z.due ? datum(z.due) : ''} · {t('vw.zahl.empfaenger')} {z.empfaenger} · <span use:tip={t('vw.zahl.zweck')}>{z.remittance_info}</span>{#if z.solidaritaetszuschlag}{' · '}{t('vw.zahl.soli', { b: geld(z.solidaritaetszuschlag) })}{/if}{#if z.kirchensteuer}{' · '}{t('vw.zahl.kist', { b: geld(z.kirchensteuer) })}{/if}</p>
            </div>
            <div class="tun">
              <span class="amount">{z.amount ? geld(z.amount) : t('vw.zahl.ohne_betrag')}</span>
              {#if z.state === 'bezahlt'}<span class="quiet">{t('vw.zahl.bezahlt_am', { tag: datum(z.paid_on) })}{#if z.bank_transaction_id}{' · '}{t('vw.zahl.bank')}{:else if z.buchung_id}{' · '}{t('vw.zahl.gebucht')}{/if}</span>
                {#if z.candidate}<button type="button" class="btn primary" disabled={busy} use:tip={t('vw.zahl.abgleichen.tip')} onclick={() => abgleichen(z.schluessel, z.candidate!, false)}>{t('vw.zahl.abgleichen')}</button>{/if}
              {:else if z.amount}
                {#if z.lastschrift}<span class="status an" use:tip={t('vw.z2.einzug.tip')}>{t('vw.z2.einzug')}</span>{/if}
                {#if offenFuer === z.schluessel}
                  <form class="inline-form" onsubmit={(e) => (e.preventDefault(), z.candidate ? abgleichen(z.schluessel, z.candidate, true) : vermerken(z.schluessel))}>
                    <label class="field"><span>{t('vw.zahl.am')}</span><input type="date" bind:value={bezahlt[z.schluessel]} required /></label>
                    {#if !z.candidate && konten.length > 1}<label class="field"><span>{t('vw.zahl.konto')}</span><select bind:value={konto}>{#each konten as k (k.bank_account_id)}<option value={k.bank_account_id}>{k.name}</option>{/each}</select></label>{/if}
                    <button class="btn primary" disabled={busy}>{z.candidate ? t('vw.zahl.abgleichen') : t('aktion.speichern')}</button>
                  </form>
                {:else if z.candidate}<button type="button" class="btn primary" use:tip={t('vw.zahl.abgleichen.tip')} onclick={() => ((offenFuer = z.schluessel), (bezahlt[z.schluessel] = z.candidate_date ?? heute()))}>{t('vw.zahl.abgleichen')}</button>
                {:else}<button type="button" class="btn" onclick={() => ((offenFuer = z.schluessel), (bezahlt[z.schluessel] = heute()))}>{t('vw.zahl.bezahlt')}</button>{/if}
              {/if}
            </div>
          </li>
        {/each}
      </ul>
    {:else}
      <p class="quiet">{t('vw.zahl.leer')}</p>
    {/if}
    <h3 class="titel">{t('vw.z2.empf')}</h3>
    <ul class="rows" data-testid="mandate">
      {#each EMPF as [x, stelle] (x)}
        <li><label class="check"><input type="checkbox" checked={mandat(x)} disabled={busy} onchange={(e) => mandatSetzen(x, stelle, e.currentTarget.checked)} /> <span>{t('vw.z2.mandat', { st: st(x), stelle: t(`vw.z2.${stelle}` as Key) })}</span></label></li>
      {/each}
    </ul>
    <p class="quiet">{t('vw.z2.empf.lead')}</p>
    {#if ausblick}
      {@const o = ausblick}
      {#if o.abschlusszahlungen.length || o.hochrechnung}
      <h3 class="titel">{t('vw.z2.ausblick')}</h3>
      <ul class="rows" data-testid="ausblick">
        {#each o.abschlusszahlungen as a (a.steuerart)}
          <li><span>{t('vw.z2.abschluss', { st: st(a.steuerart), jahr: o.year - 1 })}</span><span class="amount">{a.laut_bescheid ? `${geld(a.laut_bescheid)} · ${t('vw.z2.laut')}` : `${geld(a.rueckstellung)} · ${t('vw.z2.rueck')}`}</span></li>
        {/each}
        {#if o.hochrechnung}
          {@const h = o.hochrechnung}
          <li><span use:tip={t('vw.z2.hoch.tip')}>{t('vw.z2.ergebnis')}</span><span class="amount">{geld(h.ergebnis_bisher)} · {geld(h.ergebnis_jahr)}</span></li>
          <li><span use:tip={t('vw.z2.hoch.tip')}>{t('vw.z2.hoch', { jahr: o.year })}</span><span class="amount">{geld(h.koerperschaftsteuer)}</span></li>
          <li><span>{t('vw.z2.vz')}</span><span class="amount">{geld(h.vorauszahlungen)}</span></li>
          <li><span class="strong">{t('vw.z2.diff')}</span><span class="amount strong">{geld(h.difference)}</span></li>
        {/if}
      </ul>
      {/if}
      {#if o.hochrechnung}
        <form class="inline-form" onsubmit={(e) => (e.preventDefault(), (schwelleGesetzt = schwelle))}>
          <label class="field"><span>{t('vw.z2.schwelle')}</span><input inputmode="decimal" bind:value={schwelle} /></label>
          <button class="btn" disabled={busy}>{t('aktion.speichern')}</button>
        </form>
        {#if o.hochrechnung.notice}<Naechster text={o.hochrechnung.notice} /><p class="actions left"><a class="btn primary" href="#/steuern/verwaltung/antraege/vz">{t('vw.z2.anpassen')}</a></p>{/if}
      {/if}
      {#if o.income_tax_question}
        <h3 class="titel">{t('vw.est.titel', { jahr: o.year })}</h3>
        <Naechster text={o.income_tax_question.text} />
        {#if EST_LINK[o.income_tax_question.code]}<p class="actions left"><a class="btn" href={EST_LINK[o.income_tax_question.code][0]}>{t(EST_LINK[o.income_tax_question.code][1])}</a></p>{/if}
      {/if}
      {#if o.income_tax}
        {@const e = o.income_tax}
        {@const r = e.reserve}
        <h3 class="titel">{t('vw.est.titel', { jahr: o.year })} <span class="status">{t('vw.est.schaetzung')}</span></h3>
        <p class="quiet" data-testid="est-basis">{e.basis}</p>
        {#if r?.monthly && Number(r.monthly) > 0}
          <p class="strong" data-testid="est-monatlich">{t('vw.est.monatlich', { betrag: geld(r.monthly) })}</p>
        {:else if r?.hold && Number(r.hold) > 0}
          <p class="strong" data-testid="est-bereithalten">{t('vw.est.bereithalten', { betrag: geld(r.hold) })}</p>
        {/if}
        {#if e.reserve_question}<Naechster text={e.reserve_question.text} />{#if e.reserve_question.code === 'estimate_prepayments'}<p class="actions left"><a class="btn" href={EST_LINK.estimate_prepayments[0]}>{t(EST_LINK.estimate_prepayments[1])}</a> <button class="btn" disabled={busy} onclick={() => estSetzen('prepayments', { fixed: false })} data-testid="est-keine-vz">{t('vw.est.keine_vz')}</button></p>{/if}{/if}
        <ul class="rows" data-testid="est-schaetzung">
          {#each e.betriebe as b (b.betrieb_id)}
            <li><div class="was"><span>{t('vw.est.gewinn', { b: b.bezeichnung })}</span><p class="quiet">{t(BASIS[b.basis], { k: b.completed_months, m: b.activity_months })}</p></div><span class="amount">{geld(b.profit_year)}</span></li>
          {/each}
          {#each e.steps as s (s.key)}
            <li><div class="was"><span>{s.label}</span><p class="quiet">{s.norm}</p></div><span class="amount">{geld(s.amount)}</span></li>
          {/each}
          <li><span class="strong">{t('vw.est.summe')}</span><span class="amount strong" data-testid="est-summe">{geld(e.total)}</span></li>
          {#if e.church_tax_last_bescheid}<li><div class="was"><span>{t('vw.est.eg.kist.zeile')}</span><p class="quiet">{t('vw.est.eg.kist.nicht')}</p></div><span class="amount" data-testid="est-kist-bescheid">{geld(e.church_tax_last_bescheid)}</span></li>{/if}
          {#if r}
            <li><span>{t('vw.est.gezahlt')}</span><span class="amount">{geld(r.paid)}</span></li>
            {#each r.due as v (v.due + v.tax)}
              <li><span>{t('vw.est.faellig', { steuer: v.tax === 'gewerbesteuer' ? 'Gewerbesteuer' : 'Einkommensteuer', tag: datum(v.due) })}</span><span class="amount">{geld(v.amount)}</span></li>
            {/each}
            <li><span use:tip={t('vw.est.abschluss.tip')}>{t('vw.est.abschluss.fa')}</span><span class="amount">{geld(r.final_finanzamt)}</span></li>
            <li><span use:tip={t('vw.est.abschluss.tip')}>{t('vw.est.abschluss.gem')}</span><span class="amount">{geld(r.final_gemeinde)}</span></li>
          {/if}
        </ul>
        <h4>{t('vw.est.annahmen')}</h4>
        <ul class="quiet" data-testid="est-annahmen">
          {#each e.notes as n (n.code)}<li>{#if n.question}<strong>{t('vw.est.frage')}:</strong>&nbsp;{/if}{n.text}{#if EST_LINK[n.code]}&nbsp;<a href={EST_LINK[n.code][0]}>{t(EST_LINK[n.code][1])}</a>{/if}</li>{/each}
        </ul>
        <form class="inline-form" onsubmit={(ev) => (ev.preventDefault(), (schwelleGesetzt = schwelle))}>
          <label class="field"><span>{t('vw.z2.schwelle')}</span><input inputmode="decimal" bind:value={schwelle} /></label>
          <button class="btn" disabled={busy}>{t('vw.est.rechnen')}</button>
        </form>
        {#if e.notice}<Naechster text={e.notice} /><p class="actions left"><a class="btn primary" href="#/steuern/verwaltung/antraege/vz">{t('vw.z2.anpassen')}</a></p>{/if}
      {/if}
      {#if o.income_tax || o.income_tax_question}
        {@const b0 = app.info?.betriebe[0]}
        {@const egFrage = EG_CODES.includes(o.income_tax_question?.code ?? '') || !!o.income_tax?.notes.some((n) => EG_CODES.includes(n.code))}
        <h4>{t('vw.est.angaben')}</h4>
        <p class="quiet">{t('vw.est.angaben.lead')}</p>
        <div class="est-angaben" data-testid="est-angaben">
          {#if b0}
            <form class="inline-form" onsubmit={(ev) => (ev.preventDefault(), estSetzen('forecast', prognose ? { profit: dez(prognose) } : null, b0.id))}>
              <label class="field"><span>{t('vw.est.prognose', { b: b0.name })}</span><input inputmode="decimal" bind:value={prognose} data-testid="est-prognose" /></label>
              <button class="btn" disabled={busy}>{t('vw.est.speichern')}</button>
            </form>
          {/if}
          <form class="inline-form" onsubmit={(ev) => (ev.preventDefault(), estSetzen('other_income', weitere ? { amount: dez(weitere) } : null))}>
            <label class="field"><span>{t('vw.est.weitere')}</span><input inputmode="decimal" bind:value={weitere} data-testid="est-weitere" /></label>
            <button class="btn" disabled={busy}>{t('vw.est.speichern')}</button>
          </form>
          <details data-testid="est-lohn">
            <summary>{t('vw.est.lohn')}</summary>
            <form class="inline-form" onsubmit={(ev) => (ev.preventDefault(), lohnSpeichern())}>
              {#each LOHN as k (k)}<label class="field"><span>{t(`vw.est.lohn.${k}` as Key)}</span><input inputmode="decimal" bind:value={lohn[k]} /></label>{/each}
              <label class="field"><span>{t('vw.est.lohn.pension_cap_reduced')}</span><select bind:value={lohn.pension_cap_reduced}><option value="">{t('vw.est.offen')}</option><option value="true">{t('vw.est.ja')}</option><option value="false">{t('vw.est.nein')}</option></select></label>
              <button class="btn" disabled={busy}>{t('vw.est.speichern')}</button>
            </form>
          </details>
          <details data-testid="est-vorsorge">
            <summary>{t('vw.est.vorsorge')}</summary>
            <form class="inline-form" onsubmit={(ev) => (ev.preventDefault(), vorsorgeSpeichern())}>
              {#each VORSORGE as k (k)}<label class="field"><span>{t(`vw.est.vorsorge.${k}` as Key)}</span><input inputmode="decimal" bind:value={vorsorge[k]} /></label>{/each}
              <label class="check"><input type="checkbox" bind:checked={vorsorgeJa.krankengeld} /> <span>{t('vw.est.vorsorge.krankengeld')}</span></label>
              <label class="check"><input type="checkbox" bind:checked={vorsorgeJa.zuschuss} /> <span>{t('vw.est.vorsorge.zuschuss')}</span></label>
              <button class="btn" disabled={busy}>{t('vw.est.speichern')}</button>
            </form>
          </details>
          <details data-testid="est-kirche">
            <summary>{t('vw.est.kirche')}</summary>
            <form class="inline-form" onsubmit={(ev) => (ev.preventDefault(), kircheSpeichern())}>
              <label class="field"><span>{t('vw.est.kirche.member')}</span><select bind:value={kirche.member}><option value="">{t('vw.est.offen')}</option><option value="true">{t('vw.est.ja')}</option><option value="false">{t('vw.est.nein')}</option></select></label>
              {#if kirche.member === 'true'}
                <label class="field"><span>{t('vw.est.kirche.land')}</span><select bind:value={kirche.land} required><option value=""></option>{#each LAENDER as l (l)}<option value={l}>{t(`land.${l}` as Key) || l}</option>{/each}</select></label>
                {#if kirche.land === 'BW'}
                  <label class="field"><span>{t('vw.est.kirche.rk')}</span><select bind:value={kirche.rk}><option value="">{t('vw.est.offen')}</option><option value="true">{t('vw.est.kirche.rk.ja')}</option><option value="false">{t('vw.est.kirche.rk.nein')}</option></select></label>
                  <label class="field"><span>{t('vw.est.kirche.plz')}</span><input inputmode="numeric" autocomplete="postal-code" maxlength="5" bind:value={kirche.postcode} /></label>
                {/if}
              {/if}
              <button class="btn" disabled={busy}>{t('vw.est.speichern')}</button>
            </form>
          </details>
          {#if egFrage || estInputs.some((x) => x.kind === 'spouse')}
            <details data-testid="est-ehegatte" open={egFrage}>
              <summary>{t('vw.est.eg')}</summary>
              <p class="quiet">{t('vw.est.eg.lead')} <a href="#/privat/est/personen">{t('vw.est.eg.ehe')}</a></p>
              <form class="inline-form" onsubmit={(ev) => (ev.preventDefault(), ehegatteSpeichern())}>
                <label class="field"><span>{t('vw.est.eg.weitere')}</span><input inputmode="decimal" bind:value={eg.in_tariff} data-testid="eg-weitere" /></label>
                {#each LOHN as k (k)}<label class="field"><span>{t(`vw.est.eg.lohn.${k}` as Key)}</span><input inputmode="decimal" bind:value={egLohn[k]} /></label>{/each}
                <label class="field"><span>{t('vw.est.lohn.pension_cap_reduced')}</span><select bind:value={egLohn.pension_cap_reduced}><option value="">{t('vw.est.offen')}</option><option value="true">{t('vw.est.ja')}</option><option value="false">{t('vw.est.nein')}</option></select></label>
                {#each VORSORGE as k (k)}<label class="field"><span>{t(`vw.est.eg.vorsorge.${k}` as Key)}</span><input inputmode="decimal" bind:value={egVorsorge[k]} /></label>{/each}
                <label class="check"><input type="checkbox" bind:checked={eg.krankengeld} /> <span>{t('vw.est.vorsorge.krankengeld')}</span></label>
                <label class="check"><input type="checkbox" bind:checked={eg.zuschuss} /> <span>{t('vw.est.eg.zuschuss')}</span></label>
                <label class="field"><span>{t('vw.est.eg.kirche')}</span><select bind:value={eg.church_member} data-testid="eg-kirche"><option value="">{t('vw.est.offen')}</option><option value="true">{t('vw.est.ja')}</option><option value="false">{t('vw.est.nein')}</option></select></label>
                {#if eg.church_member === 'true'}<label class="check"><input type="checkbox" bind:checked={eg.same_church} /> <span>{t('vw.est.eg.gleiche')}</span></label>{/if}
                {#if eg.church_member !== '' && !(eg.church_member === 'true' && eg.same_church && kirche.member === 'true')}
                  <label class="field"><span>{t('vw.est.eg.kist')}</span><input inputmode="decimal" bind:value={eg.church_tax} data-testid="eg-kist" /></label>
                {/if}
                <p class="actions left"><button class="btn primary" disabled={busy} data-testid="eg-speichern">{t('vw.est.speichern')}</button> {#if estInputs.some((x) => x.kind === 'spouse')}<button type="button" class="btn" disabled={busy} onclick={() => estSetzen('spouse', null)}>{t('vw.est.eg.zurueck')}</button>{/if}</p>
              </form>
            </details>
          {/if}
          {#each gewerbeBetriebe as b (b.id)}
            {#if gewerbe[b.id]}
              <details data-testid="est-gewerbe">
                <summary>{t('vw.est.gewerbe', { b: b.name })}</summary>
                <form class="inline-form" onsubmit={(ev) => (ev.preventDefault(), gewerbeSpeichern(b.id))}>
                  <label class="field"><span>{t('vw.est.gewerbe.financing_costs')}</span><input inputmode="decimal" bind:value={gewerbe[b.id].financing_costs} /></label>
                  <label class="check"><input type="checkbox" bind:checked={gewerbe[b.id].holdings} /> <span>{t('vw.est.gewerbe.holdings')}</span></label>
                  <label class="check"><input type="checkbox" bind:checked={gewerbe[b.id].real_estate} /> <span>{t('vw.est.gewerbe.real_estate')}</span></label>
                  <button class="btn" disabled={busy}>{t('vw.est.speichern')}</button>
                </form>
              </details>
            {/if}
          {/each}
        </div>
      {/if}
    {/if}
  {:else if teil === 'antraege' && id !== 'dfv'}
    {#if !id}
      <h2 class="titel">{t('vw.an.titel')}</h2>
      <ul class="rows">
        <li><div class="was"><a class="strong" href="#/steuern/verwaltung/antraege/dfv"><Glosse text={t('vw.gr.dfv')} imLink /></a></div><a class="btn" href="#/steuern/verwaltung/antraege/dfv">{t('vw.oeffnen')}</a></li>
        {#each katalog as k (k.formular)}
          <li><div class="was"><a class="strong" href={`#/steuern/verwaltung/antraege/${ROUTE[k.formular]}`}>{k.name}</a><p class="quiet">{k.norm}</p></div><a class="btn" href={`#/steuern/verwaltung/antraege/${ROUTE[k.formular]}`}>{t('vw.oeffnen')}</a></li>
        {/each}
      </ul>
      {#if eingaben_.length}
        <h3 class="titel">{t('vw.an.deine')}</h3>
        <ul class="rows" data-testid="antraege-stand">
          {#each eingaben_ as x (x.id)}
            {@const k = katalog.find((y) => y.formular === x.formular)}
            <li><div class="was"><a class="strong" href={`#/steuern/verwaltung/antraege/${ROUTE[x.formular]}?e=${x.id}`}>{k?.name ?? x.formular}</a></div><span class="status" class:an={x.state === 'bewilligt'}>{t(`vw.an.st.${x.state}` as Key)}</span></li>
          {/each}
        </ul>
      {/if}
    {:else}
      {@const k = katalog.find((x) => x.formular === FORM[id])}
      {#if k}<h2 class="titel">{k.name}</h2>{/if}
      {#if !einr}
        <form class="inline-form" onsubmit={antragVorbereiten}>
          {#if id === 'frist' || id === 'vz'}
            <label class="field"><span>{t('vw.post.steuerart')}</span><select bind:value={af.steuerart}>{#each id === 'vz' ? ['koerperschaftsteuer', 'gewerbesteuer'] : ['koerperschaftsteuer', 'gewerbesteuer', 'umsatzsteuer'] as x}<option value={x}>{st(x)}</option>{/each}</select></label>
            <label class="field"><span>{t('vw.post.jahr')}</span><input type="number" min="2000" max="2100" bind:value={af.jahr} required /></label>
          {/if}
          {#if id === 'frist'}<label class="field"><span>{t('vw.an.bis')}</span><input type="date" bind:value={af.bis} required /></label>{/if}
          {#if id === 'vz'}<label class="field"><span>{t('vw.an.einkommen')}</span><input inputmode="decimal" bind:value={af.einkommen} required /></label>{/if}
          {#if id === 'frist' || id === 'vz'}<label class="field"><span use:tip={t('vw.wege.fall')}>{t('vw.an.begruendung')}</span><input bind:value={af.begruendung} /></label>{/if}
          {#if id === 'bank'}<label class="field"><span>{t('vw.zahl.konto')}</span><select bind:value={konto}>{#each konten as b (b.bank_account_id)}<option value={b.bank_account_id}>{b.name}</option>{/each}</select></label>{/if}
          {#if id === 'adresse'}
            <label class="field"><span>{t('vw.an.anschrift')}</span><input bind:value={af.anschrift} required /></label>
            <label class="check"><input type="checkbox" bind:checked={sitz} /> <span>{t('vw.an.sitz')}</span></label>
            {#if sitz}
              <label class="field"><span use:tip={t('vw.v3.gl.tip')}>{t('vw.v3.gl')}</span><input type="date" bind:value={verl.geschaeftsleitung_verlegt_am} /></label>
              <label class="field"><span use:tip={t('vw.v3.sitz.tip')}>{t('vw.v3.sitz')}</span><input type="date" bind:value={verl.sitz_eingetragen_am} /></label>
              <label class="field"><span use:tip={t('vw.v3.beschluss.tip')}>{t('vw.v3.beschluss')}</span><input type="date" bind:value={verl.beschlossen_am} /></label>
              <label class="field"><span>{t('vw.v3.neuersitz')}</span><input bind:value={verl.neuer_sitz} /></label>
              <label class="field"><span>{t('vw.v3.neuesfa')}</span><input bind:value={verl.neues_finanzamt} /></label>
            {:else}
              <label class="field"><span>{t('vw.an.ab')}</span><input type="date" bind:value={af.ereignis_am} required /></label>
            {/if}
          {/if}
          {#if id === 'nachricht'}
            <label class="field"><span>{t('vw.an.betreff')}</span><input bind:value={af.betreff} required /></label>
            <label class="field"><span>{t('vw.an.text')}</span><textarea bind:value={af.text} required rows="4"></textarea></label>
          {/if}
          <button class="btn primary" disabled={busy}>{t('vw.an.vorbereiten')}</button>
        </form>
      {:else}
        {@render einreichungAnsicht(einr, k?.name ?? '')}
      {/if}
    {/if}
  {:else if teil === 'antraege'}
    <h2 class="titel">{t('vw.dfv.titel', { jahr: dfvJahr })}</h2>
    <p class="lead">{t('vw.dfv.lead')}</p>
    <label class="field inline" for="dfv-jahr"><span>{t('vw.post.jahr')}</span></label>
      <select id="dfv-jahr" bind:value={dfvJahr}>{#each [jahr - 1, jahr, jahr + 1] as j}<option value={j}>{j}</option>{/each}</select>
    {#if dfv}
      <Naechster text={dfv.next_step} />
      <p>{dfv.kind === 'monatlich' ? t('vw.dfv.monatlich') : t('vw.dfv.quartal')}</p>
      <ul class="rows">
        <li><span>{t('vw.dfv.gilt_ab')}</span><span>{datum(dfv.valid_from)}</span></li>
        <li><span>{t('vw.dfv.bis')}</span><span>{datum(dfv.bis)}</span></li>
        {#if dfv.sondervorauszahlung}
          <li data-testid="kz38">
            <span>{t('vw.dfv.kz38')}{#if dfv.sondervorauszahlung.bemessungsgrundlage}<span class="quiet block">{t('vw.dfv.basis', { b: geld(dfv.sondervorauszahlung.bemessungsgrundlage) })}</span>{/if}</span>
            <span class="amount">{geld(dfv.sondervorauszahlung.kz38)}</span>
          </li>
        {/if}
      </ul>
      {#if dfv.erlaeuterung}<details open><summary>{t('vw.dfv.erlaeuterung')}</summary><p>{dfv.erlaeuterung}</p></details>{/if}
      {#if dfv.state === 'entwurf'}
        <label class="check"><input type="checkbox" bind:checked={geprueft} /> {t('vw.dfv.geprueft')}</label>
        <p class="actions left">
          <button class="btn primary" disabled={busy || !geprueft} onclick={() => tun(() => command('dauerfristverlaengerung.release', { year: dfvJahr, eingaben: eingaben(), hash: dfv!.stand_hash, checked: true }), t('toast.gespeichert'))}>{t('vw.dfv.freigeben')}</button>
        </p>
      {:else if dfv.state === 'freigegeben'}
        <p class="actions left"><button class="btn primary" disabled={busy} onclick={() => tun(async () => (blatt = (await command('dauerfristverlaengerung.transmit', { year: dfvJahr })).eingabeblatt as [string, string][]))}>{t('vw.dfv.eintragen')}</button></p>
        {#if blatt}
          <ul class="rows">{#each blatt as [k, v]}<li><span>{k}</span><span class="strong">{v}</span></li>{/each}</ul>
          <form class="inline-form" onsubmit={(e) => (e.preventDefault(), tun(() => command('dauerfristverlaengerung.mark_as_transmitted', { year: dfvJahr, transferticket: ticket }), t('toast.gespeichert')))}>
            <label class="field"><span>{t('vw.dfv.ticket')}</span><input bind:value={ticket} required /></label>
            <button class="btn primary" disabled={busy}>{t('vw.dfv.vermerken')}</button>
          </form>
        {/if}
      {:else if dfv.state === 'uebermittelt'}
        <p class="note">{t('vw.dfv.uebermittelt')}</p>
      {:else}
        <p class="note">{t('vw.dfv.nicht_noetig')}</p>
      {/if}
    {:else if (error as { code?: string } | null)?.code === 'conflict'}
      <form class="inline-form" onsubmit={(e) => (e.preventDefault(), neu++)}>
        <label class="field"><span class="term" use:tip={t('vw.dfv.erwartet.tip')}>{t('vw.dfv.erwartet')}</span><input inputmode="decimal" bind:value={erwartet} /></label>
        <button class="btn">{t('vw.dfv.berechnen')}</button>
      </form>
    {/if}
    {#if !dfv || dfv.state === 'entwurf'}
      <p class="actions left"><button type="button" class="btn" aria-expanded={externAuf} onclick={() => (externAuf = !externAuf)}>{t('vw.dfv.extern')}</button></p>
      {#if externAuf}
        <form class="inline-form" onsubmit={(e) => (e.preventDefault(), tun(() => command('dauerfristverlaengerung.record_external', { year: dfvJahr, transmitted_on: externAm, transferticket: ticket, ...(externKz38.trim() ? { kz38: typedNumber(externKz38) } : {}) }), t('toast.gespeichert')).then(() => (externAuf = false)))}>
          <label class="field"><span>{t('vw.dfv.extern_am')}</span><input type="date" bind:value={externAm} required /></label>
          <label class="field"><span>{t('vw.dfv.ticket')}</span><input bind:value={ticket} required /></label>
          <label class="field"><span>{t('vw.dfv.kz38')}</span><input inputmode="numeric" bind:value={externKz38} /></label>
          <button class="btn primary" disabled={busy}>{t('aktion.speichern')}</button>
        </form>
      {/if}
    {/if}
  {/if}
</section>

<style>
  .vorschlag {
    margin: var(--s5) 0;
    padding: var(--s4);
    border: 1px solid var(--line);
    border-radius: var(--r);
  }
  .est-angaben details {
    margin: var(--s3) 0;
  }
  .est-angaben summary {
    cursor: pointer;
    font-weight: 600;
  }
  .lead {
    margin: var(--s3) 0 var(--s5);
    font-size: var(--fs-lg);
    max-width: 780px;
  }
  .gruppen > li,
  .rows > li {
    display: flex;
    justify-content: space-between;
    align-items: center;
    gap: var(--s4);
    flex-wrap: wrap;
    padding: var(--s3) 0;
    border-bottom: 1px solid var(--line);
  }
  .punkt {
    display: inline-block;
    width: 9px;
    height: 9px;
    margin-right: var(--s2);
    border-radius: 50%;
    background: var(--dot);
  }
  .punkt.attn {
    background: var(--attn);
  }
  .was {
    min-width: 0;
    flex: 1 1 240px;
  }
  .was p {
    margin: var(--s1) 0 0;
  }
  .tun {
    display: flex;
    gap: var(--s3);
    align-items: center;
    flex-wrap: wrap;
  }
  .block {
    display: block;
  }
  .titel {
    margin: var(--s4) 0 var(--s3);
  }
  .crumbs {
    margin: 0 0 var(--s3);
  }
  .beschluss {
    margin: 0 0 var(--s3);
    padding: var(--s3) var(--s4);
    border-left: 3px solid var(--line);
    max-width: 780px;
    white-space: pre-wrap;
  }
  .hinweise {
    margin: var(--s2) 0 var(--s4);
  }
  .kal .aus .strong {
    color: var(--ink-2);
  }
  .eb-zeile {
    margin: var(--s4) 0 0;
  }
  .eb-seiten {
    display: grid;
    grid-template-columns: 1fr 1fr;
    gap: var(--s-4, 16px);
  }
  @media (max-width: 720px) {
    .eb-seiten {
      grid-template-columns: 1fr;
    }
  }
</style>
