<script lang="ts">
  // One topic of the questionnaire as a sheet with its own route. Nothing is stored before
  // "Speichern". Values that change from a date ask "Gilt ab" and show the earlier value below.
  import { command, query, Problem, type Schemas, type Warnung } from '../lib/api'
  import { meldungListe } from '../lib/steuern'
  import { flag } from '../lib/app.svelte'
  import { t, datum, monat } from '../lib/i18n.svelte'
  import { go } from '../lib/router.svelte'
  import { FORMEN, heute, type Gruppe, type MandantInfo, type Rechtsform, type Stand, type Thema } from '../lib/mandant'
  import type { Key } from '../lib/strings'
  import { tip } from '../lib/tip'
  import { toast } from '../lib/toast.svelte'
  import Sheet from '../lib/Sheet.svelte'
  import Refusal from '../lib/Refusal.svelte'
  import Warnungen from '../lib/Warnungen.svelte'
  import Choice from './Choice.svelte'
  import Klein from '../lib/Klein.svelte'
  import Kontext from '../lib/Kontext.svelte'
  import { cent, dezimal, eingabe } from '../lib/buch'

  let { thema, info, stand, gruppe, geaendert }: { thema: Thema; info: MandantInfo; stand: Stand | null; gruppe: Gruppe; geaendert: () => void } = $props()

  const zurueck = '#/konto/unternehmen'
  const trail = $derived<[string, string][]>([
    [t('konto.titel'), '#/konto/unternehmen'],
    [t(gruppe === 'privat' ? 'konto.tab.privat' : 'konto.tab.unternehmen'), zurueck],
  ])
  // The sheet starts from the values as they are and changes nothing before "Speichern".
  const anfang = () => ({
    ust: (stand?.kleinunternehmer ? 'klein' : 'ja') as 'ja' | 'klein',
    vaz: stand?.voranmeldungszeitraum ?? '',
    art: stand?.besteuerungsart ?? '',
    wj: String(stand?.wirtschaftsjahr_beginn_monat ?? 1),
    person: info.persons[0]?.id ?? '',
    form: (info.rechtsform ?? '') as Rechtsform | '',
    legal: stand?.legal_name ?? '',
    kurz: stand?.short_name ?? '',
    f: {
      anzeigename: info.display_name,
      steuernummer: info.steuernummer ?? '',
      ust_idnr: info.ust_idnr ?? '',
      finanzamt: info.finanzamt ?? '',
      strasse: info.street ?? '',
      plz: info.postal_code ?? '',
      ort: info.city ?? '',
      registergericht: info.registergericht ?? '',
      registernummer: info.registernummer ?? '',
      context: info.context ?? '',
    },
  })
  const a = anfang()

  // ust and wirtschaftsjahr: appended from a date
  let ust = $state(a.ust)
  let vaz = $state(a.vaz)
  let art = $state(a.art)
  let wjMonat = $state(a.wj)
  let giltAb = $state(heute())
  // The values of the fields of this sheet by date, newest first: what stays for earlier dates.
  type Eintrag = { feld: string; valid_from: string; wert: unknown; recorded_at: string }
  const AB: Record<string, string[]> = { ust: ['kleinunternehmer', 'voranmeldungszeitraum', 'besteuerungsart', 'taetigkeit_beginn', 'kleinunternehmer_verzicht', 'gesamtumsatz_vorjahr'], wirtschaftsjahr: ['wirtschaftsjahr_beginn_monat'] }
  let verlauf = $state<Eintrag[]>([])
  // Tätigkeitsbeginn (it decides the year of foundation and its lower limit), a Stammdatum of the
  // Betrieb, and the Verzicht on § 19 UStG, read from the history.
  let beginn = $state('')
  let beginnVorher = ''
  let verzicht = $state(false)
  let verzichtVorher = $state(false)
  // Gesamtumsatz des Vorjahres (8b919e4): typed by a person, never assumed; empty at the start.
  // Stored from 1 January of the year it decides (e-invoice transition, Kleinunternehmer limit).
  const jahr = Number(heute().slice(0, 4))
  let vorjahr = $state('')
  let vorjahrVorher = ''
  const ladeVerlauf = () =>
    AB[thema] &&
    query('master_data.history', {}).then((r: Eintrag[]) => {
      verlauf = r.filter((e) => AB[thema].includes(e.feld))
      // The Beginn is the Stammdatum of the Betrieb (the earliest one).
      beginn = beginnVorher = info.betriebe.map((b) => b.taetigkeit_beginn).filter((d): d is string => !!d).sort()[0] ?? ''
      verzicht = verzichtVorher = verlauf.some((e) => e.feld === 'kleinunternehmer_verzicht' && e.wert === true)
      const v = verlauf.find((e) => e.feld === 'gesamtumsatz_vorjahr' && e.valid_from === `${jahr}-01-01`)
      vorjahr = vorjahrVorher = v ? eingabe(cent(String(v.wert))) : ''
    })
  ladeVerlauf()

  // master data changed in place
  let f = $state(a.f)
  // The registered name and the short name for ELSTER (master data from today on); only with a way to ELSTER.
  const namen = $derived(thema === 'firma' && flag('eric'))
  let legal = $state(a.legal)
  let kurz = $state(a.kurz)
  // The first names count for every period; a change asks from when, by default the start of the
  // oldest period not transmitted yet (it is the one that goes out next).
  const namenGesetzt = !!(a.legal || a.kurz)
  let namenAb = $state(heute())
  const namenAbLaden = () =>
    thema === 'firma' &&
    flag('eric') &&
    meldungListe().then(
      (r) => (namenAb = r.rows.filter((z) => z.state !== 'uebermittelt' && z.state !== 'entfaellt').map((z) => z.von).sort()[0] ?? heute()),
      () => {},
    )
  namenAbLaden()
  const namenGeaendert = $derived(legal.trim() !== a.legal || kurz.trim() !== a.kurz)
  let vorname = $state('')
  let nachname = $state('')
  let betrieb = $state('')
  let person = $state(a.person)
  // Identifikationsnummer per Person (person.set_idnr), Steuernummer and W-IdNr. per Betrieb
  // (betrieb.set_tax_ids), as they are; changed ones are saved.
  const idnrAnfang = (): Record<string, string> => Object.fromEntries(info.persons.map((p) => [p.id, p.idnr ?? '']))
  const idnrVorher = idnrAnfang()
  const idnr = $state({ ...idnrVorher })
  const nummernAnfang = () => Object.fromEntries(info.betriebe.map((b) => [b.id, { tax_number: b.tax_number ?? '', wirtschafts_idnr: b.wirtschafts_idnr ?? '' }]))
  const nummernVorher = nummernAnfang()
  const nummern = $state(structuredClone(nummernVorher))
  // A stored Identifikationsnummer never changes: replacing it is a correction with a reason.
  const idnrKorrektur = $derived(info.persons.some((p) => !!idnrVorher[p.id] && idnr[p.id].trim() !== idnrVorher[p.id]))
  // Personengesellschaft: the persönlich haftende Gesellschafter with their Privatkonten.
  // Beginn and Ende der Tätigkeit per Betrieb, as they are; changed ones are saved.
  const zeitAnfang = () => Object.fromEntries(info.betriebe.map((b) => [b.id, { beginn: b.taetigkeit_beginn ?? '', ende: b.taetigkeit_ende ?? '' }]))
  const zeitVorher = zeitAnfang()
  const zeit = $state(structuredClone(zeitVorher))
  // A Betrieb added in this sheet arrives with the reloaded `info`: it gets its row too.
  $effect.pre(() => {
    for (const b of info.betriebe)
      if (!zeit[b.id]) {
        zeitVorher[b.id] = { beginn: b.taetigkeit_beginn ?? '', ende: b.taetigkeit_ende ?? '' }
        zeit[b.id] = { ...zeitVorher[b.id] }
        nummernVorher[b.id] = { tax_number: b.tax_number ?? '', wirtschafts_idnr: b.wirtschafts_idnr ?? '' }
        nummern[b.id] = { ...nummernVorher[b.id] }
      }
    for (const p of info.persons) if (idnr[p.id] === undefined) idnr[p.id] = idnrVorher[p.id] = p.idnr ?? ''
  })
  let gesellschafter = $state<Schemas['Gesellschafter'][]>([])
  let gsName = $state('')
  const gsLaden = () => thema === 'gesellschafter' && query('gesellschafter.list', {}).then((g) => (gesellschafter = g), (e) => (error = e))
  gsLaden()
  let taetigkeit = $state<'gewerbebetrieb' | 'freiberuflich' | ''>('')
  // Rechtsform (D-273): after the first Meldung a change needs a Begründung (I-26).
  let form = $state(a.form)
  let grund = $state('')
  const mitGrund = $derived(info.gemeldet && !!info.rechtsform && form !== info.rechtsform)
  /** Answers the question for a Betrieb stated before it was asked. */
  async function artSetzen(b: MandantInfo['betriebe'][number], art: 'gewerbebetrieb' | 'freiberuflich') {
    error = null
    try {
      await command('betrieb.set_activity', { betrieb_id: b.id, start: b.taetigkeit_beginn ?? null, end: b.taetigkeit_ende ?? null, taetigkeitsart: art })
      geaendert()
      toast(t('toast.gespeichert'))
    } catch (err) {
      error = err
    }
  }

  let error = $state<unknown>(null)
  /** The spelling a refusal proposes for a name, to take over with one click (never applied silently). */
  const vorschlag = $derived(error instanceof Problem ? (error.retry_payload as { legal_name?: string; short_name?: string } | undefined) : undefined)
  let warnungen = $state<Warnung[] | undefined>()
  let busy = $state(false)

  const leer = (v: string) => (v.trim() === '' ? null : v.trim())
  const FELDER: Record<string, (keyof typeof f)[]> = {
    firma: ['anzeigename', 'strasse', 'plz', 'ort', 'steuernummer', 'ust_idnr', 'finanzamt', 'context'],
    register: ['registergericht', 'registernummer'],
    personen: ['steuernummer', 'finanzamt', 'context'],
  }
  // A household has no company sheet: its address is asked with the Personen (the Einkommensteuererklärung needs it).
  const felder = $derived(thema === 'personen' && gruppe === 'privat' ? (['strasse', 'plz', 'ort', ...FELDER.personen] as (keyof typeof f)[]) : (FELDER[thema] ?? []))
  /** The API name of a form field. */
  const api = (k: string) => ({ anzeigename: 'display_name', strasse: 'street', plz: 'postal_code', ort: 'city' } as Record<string, string>)[k] ?? k
  // I-26: after the first Meldung name, Steuernummer and USt-IdNr. change only with a Begründung.
  let idGrund = $state('')
  const identitaetGeaendert = $derived(
    info.gemeldet && (f.anzeigename.trim() !== info.display_name || felder.some((k) => (k === 'steuernummer' || k === 'ust_idnr') && leer(f[k]) !== (info[k] ?? null))),
  )

  async function speichern(e: SubmitEvent) {
    e.preventDefault()
    busy = true
    error = null
    warnungen = undefined
    try {
      if (thema === 'ust' || thema === 'wirtschaftsjahr') {
        const p: Parameters<typeof command<'master_data.set_from'>>[1] = { valid_from: giltAb }
        let gesendet = false
        if (thema === 'ust') {
          // The start of the activity is a day of its own, so it is set first with that day.
          if (beginn && beginn !== beginnVorher) {
            if (beginn === giltAb) p.taetigkeit_beginn = true
            else await command('master_data.set_from', { valid_from: beginn, taetigkeit_beginn: true })
            beginnVorher = beginn
            gesendet = true
          }
          if (vorjahr.trim() && vorjahr !== vorjahrVorher) {
            await command('master_data.set_from', { valid_from: `${jahr}-01-01`, gesamtumsatz_vorjahr: dezimal(cent(vorjahr) ?? 0) })
            vorjahrVorher = vorjahr
            gesendet = true
          }
          if (ust === 'ja' && verzicht && !verzichtVorher) p.kleinunternehmer_verzicht = true
          else if ((ust === 'klein') !== !!stand?.kleinunternehmer || stand?.kleinunternehmer == null) p.kleinunternehmer = ust === 'klein'
          if (ust === 'ja' && vaz && vaz !== stand?.voranmeldungszeitraum) p.voranmeldungszeitraum = vaz as Stand['voranmeldungszeitraum']
          if (ust === 'ja' && art && art !== stand?.besteuerungsart) p.besteuerungsart = art as Stand['besteuerungsart']
        } else if (Number(wjMonat) !== stand?.wirtschaftsjahr_beginn_monat) p.wirtschaftsjahr_beginn_monat = Number(wjMonat)
        if (Object.keys(p).length > 1) warnungen = (await command('master_data.set_from', p)).warnings
        else if (!gesendet) return go(zurueck)
        ladeVerlauf()
        geaendert()
        toast(t('toast.gespeichert'))
      } else if (thema === 'gesellschafter') {
        if (!gsName.trim()) return go(zurueck)
        await command('gesellschafter.create', { name: gsName.trim(), haftung: 'vollhafter' })
        gsName = ''
        await gsLaden()
        toast(t('toast.gespeichert'))
      } else if (thema === 'rechtsform') {
        if (form && form !== info.rechtsform) await command('legal_form.set', { rechtsform: form }, { begruendung: mitGrund ? grund.trim() : undefined })
        geaendert()
        toast(t('toast.gespeichert'))
        go(zurueck)
      } else if (thema === 'betriebe') {
        const hinweise: Warnung[] = []
        for (const b of info.betriebe) {
          const z = zeit[b.id]
          if (z.beginn === zeitVorher[b.id].beginn && z.ende === zeitVorher[b.id].ende) continue
          const r = await command('betrieb.set_activity', { betrieb_id: b.id, start: z.beginn || null, end: z.ende || null })
          zeitVorher[b.id] = { ...z }
          if (r.notice) hinweise.push({ code: 'taetigkeit', text: r.notice })
        }
        for (const b of info.betriebe) {
          const n = nummern[b.id]
          const v = nummernVorher[b.id]
          const geaendert = (k: 'tax_number' | 'wirtschafts_idnr') => (n[k].trim() !== v[k] ? n[k].trim() : undefined)
          if (geaendert('tax_number') === undefined && geaendert('wirtschafts_idnr') === undefined) continue
          await command('betrieb.set_tax_ids', { betrieb_id: b.id, tax_number: geaendert('tax_number'), wirtschafts_idnr: geaendert('wirtschafts_idnr'), valid_from: heute() })
          nummernVorher[b.id] = { tax_number: n.tax_number.trim(), wirtschafts_idnr: n.wirtschafts_idnr.trim() }
        }
        if (betrieb.trim()) await command('betrieb.create', { name: betrieb.trim(), person_id: person, taetigkeitsart: taetigkeit as 'gewerbebetrieb' | 'freiberuflich' })
        betrieb = ''
        taetigkeit = ''
        warnungen = hinweise
        geaendert()
        toast(t('toast.gespeichert'))
      } else {
        if (thema === 'personen')
          for (const p of info.persons) {
            const x = idnr[p.id].trim()
            if (!x || x === idnrVorher[p.id]) continue
            await command('person.set_idnr', { person_id: p.id, idnr: x, valid_from: heute() }, { begruendung: idnrVorher[p.id] ? idGrund.trim() : undefined })
            idnrVorher[p.id] = x
          }
        if (thema === 'personen' && vorname.trim()) {
          await command('person.create', { first_name: vorname.trim(), last_name: nachname.trim() })
          vorname = nachname = ''
        }
        if (namen) {
          // An emptied name takes the earlier one back.
          const p: Parameters<typeof command<'master_data.set_from'>>[1] = { valid_from: namenGesetzt ? namenAb : heute() }
          if (legal.trim() !== a.legal) p.legal_name = legal.trim()
          if (kurz.trim() !== a.kurz) p.short_name = kurz.trim()
          if (Object.keys(p).length > 1) await command('master_data.set_from', p)
        }
        // The context is cleared with an empty string (null leaves it as it is).
        const vorher = Object.fromEntries(felder.map((k) => [api(k), k === 'anzeigename' ? info.display_name : k === 'context' ? (info.context ?? '') : ((info as Record<string, unknown>)[api(k)] ?? null)]))
        const nachher = Object.fromEntries(felder.map((k) => [api(k), k === 'anzeigename' || k === 'context' ? f[k].trim() : leer(f[k])]))
        if (JSON.stringify(vorher) !== JSON.stringify(nachher)) {
          const r = await command('master_data.set', nachher as never, { begruendung: identitaetGeaendert ? idGrund.trim() : undefined })
          warnungen = r.warnings
          // A change in place can be taken back: the earlier values are set again (before the first
          // Meldung; after it a change of the identity is a recorded change with its reason).
          if (identitaetGeaendert) toast(t('toast.gespeichert'))
          else toast(t('toast.gespeichert'), () => command('master_data.set', vorher as never).then(geaendert))
        } else toast(t('toast.gespeichert'))
        geaendert()
        if (!warnungen?.length) go(zurueck)
      }
    } catch (err) {
      error = err
    } finally {
      busy = false
    }
  }

  function wertText(e: Eintrag): string {
    if (e.feld === 'kleinunternehmer') return e.wert ? t('wert.kleinunternehmer') : t('wert.regelbesteuerung')
    if (e.feld === 'voranmeldungszeitraum') return t(`wert.vaz.${e.wert}` as Key)
    if (e.feld === 'besteuerungsart') return t(`wert.besteuerung.${e.wert}` as Key)
    if (e.feld === 'taetigkeit_beginn' || e.feld === 'kleinunternehmer_verzicht') return t(e.wert ? 'organ.ja' : 'organ.nein')
    const m = Number(e.wert)
    return m === 1 ? t('wert.kalenderjahr') : t('wert.wj_ab', { monat: monat(m) })
  }
</script>

<Sheet title={t(`thema.${thema}` as Key)} sub={t(`thema.${thema}.sub` as Key)} close={zurueck} {trail}>
  <form id="thema-form" onsubmit={speichern}>
    {#if thema === 'ust'}
      <Choice
        name="ust"
        frage={t('frage.ust')}
        bind:value={ust}
        options={[
          ['ja', t('antwort.ust.ja'), null],
          ['klein', t('antwort.ust.klein'), 'folge.kleinunternehmer'],
        ]}
      />
      {#if ust === 'klein'}<Klein immer />{/if}
      <div class="field">
        <label for="vorjahr" use:tip={t('feld.gesamtumsatz_vorjahr.tip')}>{t('feld.gesamtumsatz_vorjahr', { jahr: jahr - 1 })}</label>
        <input id="vorjahr" inputmode="decimal" bind:value={vorjahr} placeholder={t('feld.gesamtumsatz_vorjahr.leer')} />
      </div>
      {#if ust === 'klein' || verzicht}
        <div class="field">
          <label for="beginn" use:tip={t('feld.taetigkeit_beginn.tip')}>{t('feld.taetigkeit_beginn')}</label>
          <input id="beginn" type="date" bind:value={beginn} required={ust === 'klein'} />
        </div>
      {/if}
      {#if ust === 'ja'}
        <label class="check"><input type="checkbox" bind:checked={verzicht} disabled={verzichtVorher} /><span use:tip={t('feld.verzicht.tip')}>{t('feld.verzicht')}</span></label>
        <Choice
          name="vaz"
          frage={t('frage.vaz')}
          bind:value={vaz}
          ueblich="quartal"
          ueblichQuelle="folge.vaz.quartal"
          options={[
            ['monat', t('wert.vaz.monat'), 'folge.vaz.monat'],
            ['quartal', t('wert.vaz.quartal'), 'folge.vaz.quartal'],
            ['befreit', t('wert.vaz.befreit'), 'folge.vaz.befreit'],
          ]}
        />
        <Choice
          name="art"
          frage={t('frage.besteuerung')}
          bind:value={art}
          ueblich="soll"
          ueblichQuelle="folge.besteuerung.soll"
          options={[
            ['soll', t('wert.besteuerung.soll'), 'folge.besteuerung.soll'],
            ['ist', t('wert.besteuerung.ist'), 'folge.besteuerung.ist'],
          ]}
        />
      {/if}
    {:else if thema === 'wirtschaftsjahr'}
      <div class="field">
        <label for="wj">{t('frage.wirtschaftsjahr')}</label>
        <select id="wj" bind:value={wjMonat}>
          {#each Array.from({ length: 12 }, (_, i) => i + 1) as m}<option value={String(m)}>{m === 1 ? `${monat(1)} (${t('wert.kalenderjahr')})` : monat(m)}</option>{/each}
        </select>
      </div>
    {:else if thema === 'firma' || thema === 'register' || thema === 'personen'}
      {#if thema === 'personen'}
        <h3>{t('fakt.personen')}</h3>
        <ul class="plain">
          {#each info.persons as p (p.id)}
            <li>
              <div class="field">
                <label for={`p-idnr-${p.id}`} use:tip={t('feld.idnr.tip')}>{t('feld.idnr', { name: `${p.first_name} ${p.last_name}` })}</label>
                <input id={`p-idnr-${p.id}`} bind:value={idnr[p.id]} inputmode="numeric" maxlength="11" autocomplete="off" />
              </div>
            </li>
          {/each}
        </ul>
        {#if gruppe === 'privat' && info.persons.length === 1}
          <fieldset>
            <legend use:tip={t('personen.zweite.tip')}>{t('personen.zweite')}</legend>
            <div class="field"><label for="p-vor">{t('feld.vorname')}</label><input id="p-vor" bind:value={vorname} autocomplete="off" /></div>
            <div class="field"><label for="p-nach">{t('feld.nachname')}</label><input id="p-nach" bind:value={nachname} autocomplete="off" /></div>
          </fieldset>
        {/if}
      {/if}
      {#each felder as k (k)}
        {#if k === 'context'}
          <Kontext bind:value={f.context} privat={gruppe === 'privat'} />
        {:else}
          <div class="field">
            <label for={`f-${k}`} use:tip={t(`feld.${k}.tip` as Key)}>{t(`feld.${k}` as Key)}</label>
            <input id={`f-${k}`} bind:value={f[k]} autocomplete="off" required={k === 'anzeigename'} />
          </div>
        {/if}
      {/each}
      {#if namen}
        <div class="field" data-flag="eric">
          <label for="f-legal" use:tip={t('feld.legal_name.tip')}>{t('feld.legal_name')}</label>
          <input id="f-legal" bind:value={legal} autocomplete="off" placeholder={f.anzeigename} />
        </div>
        <div class="field" data-flag="eric">
          <label for="f-kurz" use:tip={t('feld.short_name.tip')}>{t('feld.short_name')}</label>
          <input id="f-kurz" bind:value={kurz} autocomplete="off" maxlength="45" />
        </div>
        {#if namenGesetzt && namenGeaendert}
          <div class="field" data-flag="eric">
            <label for="f-namen-ab" use:tip={t('feld.namen_ab.tip')}>{t('feld.gilt_ab')}</label>
            <input id="f-namen-ab" type="date" bind:value={namenAb} required />
          </div>
        {/if}
        {#if vorschlag?.legal_name || vorschlag?.short_name}
          <p class="actions left"><button type="button" class="link-btn" onclick={() => (vorschlag?.legal_name ? (legal = vorschlag.legal_name) : (kurz = vorschlag?.short_name ?? kurz), (error = null))}>{t('feld.name_vorschlag', { name: vorschlag.legal_name ?? vorschlag.short_name ?? '' })}</button></p>
        {/if}
      {/if}
      {#if identitaetGeaendert || idnrKorrektur}
        <div class="field">
          <label for="id-grund" use:tip={t('id.grund.tip')}>{t('id.grund')}</label>
          <textarea id="id-grund" bind:value={idGrund} required rows="2"></textarea>
        </div>
      {/if}
    {:else if thema === 'gesellschafter'}
      <ul class="plain" data-testid="gesellschafter">{#each gesellschafter as g (g.gesellschafter_id)}<li>{g.name}<span class="quiet">, {t('gs.konten', { entnahme: g.entnahme_konto, einlage: g.einlage_konto })}</span></li>{:else}<li class="quiet">{t('wert.keine')}</li>{/each}</ul>
      <h3>{t('gs.neu')}</h3>
      <div class="field"><label for="gs-name" use:tip={t('gs.name.tip')}>{t('gs.name')}</label><input id="gs-name" bind:value={gsName} autocomplete="off" /></div>
      <p class="quiet small">{t('gs.kommanditist')}</p>
    {:else if thema === 'rechtsform'}
      <div class="field">
        <label for="rf" use:tip={t('thema.rechtsform.tip')}>{t('fakt.rechtsform')}</label>
        <select id="rf" bind:value={form} required>
          {#if !info.rechtsform}<option value="" disabled>{t('wert.offen')}</option>{/if}
          {#each FORMEN[gruppe === 'gesellschaft' ? 'gesellschaft' : 'firma'] as k (k)}<option value={k}>{t(`rf.${k}` as Key)}</option>{/each}
        </select>
      </div>
      {#if mitGrund}
        <div class="field">
          <label for="rf-grund" use:tip={t('rf.grund.tip')}>{t('rf.grund')}</label>
          <textarea id="rf-grund" bind:value={grund} required rows="2"></textarea>
        </div>
      {/if}
    {:else if thema === 'betriebe'}
      <ul class="plain">
        {#each info.betriebe as b (b.id)}
          {@const p = info.persons.find((x) => x.id === b.person_id)}
          <li>
            <fieldset>
              <legend>{b.name}{#if p}<span class="quiet">, {p.first_name} {p.last_name}</span>{/if}{#if b.taetigkeitsart}<span class="quiet">, {t(`ta.${b.taetigkeitsart}`)}</span>{/if}</legend>
              <div class="satz zwei">
                <div class="field"><label for={`b-beginn-${b.id}`} use:tip={t('feld.taetigkeit_beginn.tip')}>{t('feld.taetigkeit_beginn')}</label><input id={`b-beginn-${b.id}`} type="date" bind:value={zeit[b.id].beginn} /></div>
                <div class="field"><label for={`b-ende-${b.id}`} use:tip={t('feld.taetigkeit_ende.tip')}>{t('feld.taetigkeit_ende')}</label><input id={`b-ende-${b.id}`} type="date" bind:value={zeit[b.id].ende} /></div>
              </div>
              {#if nummern[b.id]}
                <div>
                  <div class="field"><label for={`b-stnr-${b.id}`} use:tip={t('feld.betrieb_steuernummer.tip')}>{t('feld.steuernummer')}</label><input id={`b-stnr-${b.id}`} bind:value={nummern[b.id].tax_number} autocomplete="off" /></div>
                  <div class="field"><label for={`b-widnr-${b.id}`} use:tip={t('feld.wirtschafts_idnr.tip')}>{t('feld.wirtschafts_idnr')}</label><input id={`b-widnr-${b.id}`} bind:value={nummern[b.id].wirtschafts_idnr} autocomplete="off" /></div>
                </div>
              {/if}
              {#if !b.taetigkeitsart}
                <label class="inline missing"><span>{t('ta.fehlt')}</span>
                  <select onchange={(e) => artSetzen(b, (e.currentTarget as HTMLSelectElement).value as 'gewerbebetrieb' | 'freiberuflich')}>
                    <option value="" selected disabled>{t('wert.offen')}</option>
                    <option value="gewerbebetrieb">{t('ta.gewerbebetrieb')}</option>
                    <option value="freiberuflich">{t('ta.freiberuflich')}</option>
                  </select>
                </label>
              {/if}
            </fieldset>
          </li>
        {:else}<li class="quiet">{t('wert.keine')}</li>{/each}
      </ul>
      <h3>{t('betriebe.neu')}</h3>
      <div class="field"><label for="b-name">{t('feld.bezeichnung')}</label><input id="b-name" bind:value={betrieb} required={!info.betriebe.length} autocomplete="off" /></div>
      <div class="field">
        <label for="b-art">{t('ta.fehlt')}</label>
        <select id="b-art" bind:value={taetigkeit} required={!!betrieb.trim()}>
          <option value="" disabled>{t('wert.offen')}</option>
          <option value="gewerbebetrieb">{t('ta.gewerbebetrieb')}</option>
          <option value="freiberuflich">{t('ta.freiberuflich')}</option>
        </select>
      </div>
      {#if info.persons.length > 1}
        <div class="field">
          <label for="b-person">{t('feld.person')}</label>
          <select id="b-person" bind:value={person}>{#each info.persons as p (p.id)}<option value={p.id}>{p.first_name} {p.last_name}</option>{/each}</select>
        </div>
      {/if}
    {/if}

    {#if thema === 'ust' || thema === 'wirtschaftsjahr'}
      <div class="field">
        <label for="gilt-ab" use:tip={t('feld.gilt_ab.tip')}>{t('feld.gilt_ab')}</label>
        <input id="gilt-ab" type="date" bind:value={giltAb} required />
      </div>
      <section class="verlauf" aria-labelledby="verlauf-h">
        <h3 id="verlauf-h">{t('verlauf.titel')}</h3>
        <ul class="plain">
          {#each verlauf as e (e.feld + e.valid_from)}
            <li><span class="quiet">{t('verlauf.ab', { datum: datum(e.valid_from) })}</span> {t(e.feld === 'taetigkeit_beginn' ? 'feld.taetigkeit_beginn' : e.feld === 'kleinunternehmer_verzicht' ? 'feld.verzicht' : (`fakt.${e.feld === 'kleinunternehmer' ? 'kleinunternehmer' : e.feld === 'voranmeldungszeitraum' ? 'vaz' : e.feld === 'besteuerungsart' ? 'besteuerungsart' : 'wirtschaftsjahr'}` as Key))}: {wertText(e)}</li>
          {:else}<li class="quiet">{t('verlauf.leer')}</li>{/each}
        </ul>
      </section>
    {/if}
    <Warnungen {warnungen} />
    <Refusal {error} />
  </form>
  {#snippet foot()}
    <a class="btn" href={zurueck}>{t('aktion.abbrechen')}</a>
    <button class="btn primary" form="thema-form" disabled={busy}>{t('aktion.speichern')}</button>
  {/snippet}
</Sheet>
