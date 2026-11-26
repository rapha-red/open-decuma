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
  import { seg, route, setQuery } from '../lib/router.svelte'
  import { tip } from '../lib/tip'
  import { toast } from '../lib/toast.svelte'
  import { geld, typedNumber } from '../lib/buch'
  import { heute } from '../lib/mandant'
  import type { Key } from '../lib/strings'
  import Refusal from '../lib/Refusal.svelte'
  import Naechster from '../lib/Naechster.svelte'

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
    query('bescheid.liste', {}).then((r) => (bescheide = r), (e) => (error = e))
    if (teil === '' || teil === 'zahlungen') query('steuerzahlungen.plan', { jahr }).then((r) => (plan = r), (e) => (error = e))
    if (teil === 'ausschuettung' && !id) query('ausschuettung.rahmen', { geschaeftsjahr: jahr - 1 }).then((r) => (rahmen = r), (e) => (error = e))
    if (teil === 'ausschuettung' && id) query('ausschuettung.beschluss_lesen', { id }).then((r) => (beschluss = r), (e) => (error = e))
    if (teil === 'ausschuettung') query('bankkonto.liste', {}).then((r) => ((konten = r.bankkonten.filter((k) => !k.geschlossen_am)), (konto ||= konten[0]?.bankkonto_id ?? '')), () => {})
    if (teil === '' || teil === 'gruendung') query('gruendung.checkliste', {}).then((r) => (gruendung = r), (e) => (error = e))
    if (teil === '') query('pflichten.kalender', { jahr }).then((r) => (kalender = r), (e) => (error = e))
    if (teil === 'zahlungen') query('bankkonto.liste', {}).then((r) => ((konten = r.bankkonten.filter((k) => !k.geschlossen_am)), (konto ||= konten[0]?.bankkonto_id ?? '')), (e) => (error = e))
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
  const offeneZahlungen = $derived((plan?.zeilen ?? []).filter((z) => z.zustand === 'offen' && z.faellig && z.faellig >= heute()))
  const st = (x: string) => t(`vw.st.${x}` as Key) || x

  // ---------- Post ----------
  const bescheid = $derived(bescheide.find((b) => b.id === id))
  let form = $state({ steuerart: 'koerperschaftsteuer', jahr: String(jahr - 1), art: 'jahresbescheid', datum: heute(), bekanntgabeweg: 'post' as 'post' | 'elektronisch' | 'datenabruf' })
  let formAuf = $state(false)
  const erfassen = (ev: SubmitEvent) => {
    ev.preventDefault()
    tun(async () => {
      const b = await command('bescheid.erfassen', { ...form, jahr: Number(form.jahr) })
      formAuf = false
      location.hash = `#/steuern/verwaltung/post/${b.id}`
    }, t('toast.gespeichert'))
  }

  // ---------- Zahlungen ----------
  const filter = $derived(route.query['f.zustand'] ?? 'offen')
  const zahlZeilen = $derived((plan?.zeilen ?? []).filter((z) => filter === 'alle' || z.zustand === filter))
  let bezahlt = $state<Record<string, string>>({})
  let konten = $state<Schemas['Bankkonto'][]>([])
  let konto = $state('')
  const vermerken = (schluessel: string) => tun(() => command('steuerzahlung.vermerken', { jahr, schluessel, gezahlt_am: bezahlt[schluessel] || heute(), bankkonto_id: konto }), t('toast.gespeichert')).then(() => (offenFuer = ''))
  const abgleichen = (schluessel: string, umsatz_id: string, offen: boolean) => tun(() => command('steuerzahlung.abgleichen', { jahr, schluessel, umsatz_id, ...(offen ? { gezahlt_am: bezahlt[schluessel] || heute() } : {}) }), t('toast.gespeichert'))
  let offenFuer = $state('')

  // ---------- further duties (Feststellung and Offenlegung live in Steuern > Jahresabschluss) ----------
  let kalender = $state<Schemas['Kalender'] | null>(null)
  let grundFuer = $state('')
  let grund = $state('')
  const zuruecklegen = (pflicht: string) => tun(() => command('pflicht.zuruecklegen', { pflicht, grund }), t('toast.gespeichert')).then(() => (grundFuer = ''))
  const aufnehmen = (pflicht: string) => tun(() => command('pflicht.aufnehmen', { pflicht }), t('toast.gespeichert'))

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
      const b = await command('ausschuettung.beschliessen', { geschaeftsjahr: jahr - 1, beschluss_am: aus.beschluss_am, betrag: typedNumber(aus.betrag), ...(aus.auszahlungstag ? { auszahlungstag: aus.auszahlungstag } : {}), gesellschafter: ges.map((g) => ({ ...g, anteil_prozent: typedNumber(g.anteil_prozent) })) })
      location.hash = `#/steuern/verwaltung/ausschuettung/${b.id}`
    }, t('toast.gespeichert'))
  }
  const unterschreiben = (ev: SubmitEvent) => {
    ev.preventDefault()
    tun(async () => {
      const d = await hochladen(signiert!)
      const b = await command('beleg.einliefern', { seiten: [d.hash] })
      await command('ausschuettung.unterschrieben', { id, am: signiertAm, beleg_id: b.beleg_id })
    }, t('toast.gespeichert'))
  }
  const ausBuchen = () => tun(() => command('ausschuettung.buchen', { beschluss_id: id, bankkonto_id: konto }), t('toast.gespeichert'))

  // ---------- Anträge (Einreichungen) ----------
  const FORM: Record<string, string> = { frist: 'fristverlaengerung', vz: 'vorauszahlung_anpassen', bank: 'bankverbindung', adresse: 'adresse', nachricht: 'sonstige_nachricht' }
  const ROUTE = Object.fromEntries(Object.entries(FORM).map(([r, f]) => [f, r]))
  let katalog = $state<Schemas['Katalogeintrag'][]>([])
  let einr = $state<Schemas['Einreichung'] | null>(null)
  let eingaben_ = $state<Schemas['Einreichung'][]>([])
  let hinweise = $state<string[]>([])
  let af = $state<Record<string, string>>({ steuerart: 'koerperschaftsteuer', jahr: String(jahr), bis: '', begruendung: '', einkommen: '', anschrift: '', ereignis_am: heute(), betreff: '', text: '' })
  let sitz = $state(true)
  let anGeprueft = $state(false)
  let ein = $state({ am: heute(), referenz: '' })
  let antw = $state({ ergebnis: 'bewilligt', am: heute(), gewaehrter_tag: '' })
  // Every Antrag starts empty: what was typed for one never shows in another.
  $effect(() => {
    void id
    af = { steuerart: 'koerperschaftsteuer', jahr: String(jahr), bis: '', begruendung: '', einkommen: '', anschrift: '', ereignis_am: heute(), betreff: '', text: '' }
    sitz = true
    anGeprueft = false
    ein = { am: heute(), referenz: '' }
    antw = { ergebnis: 'bewilligt', am: heute(), gewaehrter_tag: '' }
    hinweise = []
  })
  $effect(() => {
    void neu
    if (teil !== 'antraege' || id === 'dfv') return
    error = null
    query('antrag.katalog', {}).then((r) => (katalog = r), (e) => (error = e))
    if (!id) query('einreichung.liste', {}).then((r) => (eingaben_ = r.filter((x) => x.art === 'antrag')), () => {})
    if (id === 'bank') query('bankkonto.liste', {}).then((r) => ((konten = r.bankkonten.filter((k) => !k.geschlossen_am)), (konto ||= konten[0]?.bankkonto_id ?? '')), () => {})
    const e = route.query.e
    if (e) query('einreichung.lesen', { id: e }).then((r) => (einr = r), (x) => (error = x))
    else einr = null
  })
  const antragDaten = (f: string) =>
    f === 'fristverlaengerung'
      ? { steuerart: af.steuerart, jahr: Number(af.jahr), bis: af.bis, begruendung: af.begruendung }
      : f === 'vorauszahlung_anpassen'
        ? { steuerart: af.steuerart, jahr: Number(af.jahr), ...(af.einkommen ? { einkommen: typedNumber(af.einkommen) } : {}), begruendung: af.begruendung }
        : f === 'bankverbindung'
          ? { bankkonto_id: konto }
          : f === 'adresse'
            ? { anschrift: af.anschrift, ereignis_am: af.ereignis_am, sitzverlegung: sitz }
            : { betreff: af.betreff, text: af.text }
  const antragVorbereiten = (ev: SubmitEvent) => {
    ev.preventDefault()
    const f = FORM[id]
    tun(async () => {
      const r = await command('antrag.vorbereiten', { formular: f, ...antragDaten(f) } as never)
      hinweise = r.hinweise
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
    if (e) query('einreichung.lesen', { id: e }).then((r) => ((einspruch = r), (ergaenzt = Object.fromEntries((r.inhalt.felder ?? []).filter(([k]) => OFFEN.includes(k))))), (x) => (error = x))
  })
  const einspruchSpeichern = (ev: SubmitEvent) => {
    ev.preventDefault()
    const e = einspruch!
    const felder = (e.inhalt.felder ?? []).map(([k, v]) => [k, OFFEN.includes(k) ? (ergaenzt[k] ?? '') : v] as [string, string])
    tun(() => command('einreichung.aendern', { id: e.id, inhalt: { ...e.inhalt, felder } }), t('toast.gespeichert'))
  }

  // ---------- Gründung ----------
  let gruendung = $state<Schemas['Gruendungscheckliste'] | null>(null)
  let gt = $state({ beurkundung: '', eintragung: '', beginn: '' })
  const gruendungSetzen = (ev: SubmitEvent) => {
    ev.preventDefault()
    tun(() => command('gruendung.beginnen', Object.fromEntries(Object.entries(gt).filter(([, v]) => v))), t('toast.gespeichert'))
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
    query('dauerfristverlaengerung.lesen', { jahr: dfvJahr, eingaben: eingaben() }).then((r) => (dfv = r), (e) => ((dfv = null), (error = e)))
  })
</script>

{#snippet einreichungAnsicht(e: Schemas['Einreichung'], name: string)}
    <Naechster text={e.naechster_schritt} />
    <ul class="rows" data-testid="antrag-felder">{#each e.inhalt.felder as [l, v] (l)}<li><span>{l}</span><span>{v}</span></li>{/each}</ul>
    {#if e.inhalt.text}<blockquote class="beschluss">{e.inhalt.text}</blockquote>
      <p class="actions left"><button type="button" class="btn" onclick={() => navigator.clipboard?.writeText(e.inhalt.text ?? '').then(() => toast(t('vw.aus.kopieren')))}>{t('vw.aus.kopieren')}</button></p>{/if}
    {#each hinweise as h}<p class="note">{h}</p>{/each}
    {#if e.zustand === 'vorbereitet'}
      <form class="inline-form" onsubmit={(ev) => (ev.preventDefault(), tun(() => command('einreichung.freigeben', { id: e.id, hash: e.hash, geprueft: anGeprueft }), t('toast.gespeichert')))}>
        <label class="check"><input type="checkbox" bind:checked={anGeprueft} required /> <span>{t('vw.dfv.geprueft')}</span></label>
        <button class="btn primary" disabled={busy}>{t('vw.dfv.freigeben')}</button>
      </form>
    {:else if e.zustand === 'freigegeben'}
      <details><summary>{t('vw.dfv.eintragen')}</summary><p class="quiet">{t('vw.an.weg', { name })}</p></details>
      <form class="inline-form" onsubmit={(ev) => (ev.preventDefault(), tun(() => command('einreichung.als_eingereicht_vermerken', { id: e.id, ...ein }), t('toast.gespeichert')))}>
        <label class="field"><span>{t('vw.an.eingereicht')}</span><input type="date" bind:value={ein.am} required /></label>
        <label class="field"><span>{t('vw.dfv.ticket')}</span><input bind:value={ein.referenz} required /></label>
        <button class="btn primary" disabled={busy}>{t('aktion.speichern')}</button>
      </form>
    {:else if e.zustand === 'eingereicht'}
      <form class="inline-form" onsubmit={(ev) => (ev.preventDefault(), tun(() => command('einreichung.antwort_erfassen', { id: e.id, ergebnis: antw.ergebnis, am: antw.am, ...(antw.gewaehrter_tag ? { gewaehrter_tag: antw.gewaehrter_tag } : {}) }), t('toast.gespeichert')))}>
        <label class="field"><span>{t('vw.an.antwort')}</span><select bind:value={antw.ergebnis}><option value="bewilligt">{t('vw.an.bewilligt')}</option><option value="abgelehnt">{t('vw.an.abgelehnt')}</option></select></label>
        <label class="field"><span>{t('vw.an.am')}</span><input type="date" bind:value={antw.am} required /></label>
        {#if id === 'frist' && antw.ergebnis === 'bewilligt'}<label class="field"><span>{t('vw.an.gewaehrt')}</span><input type="date" bind:value={antw.gewaehrter_tag} required /></label>{/if}
        <button class="btn primary" disabled={busy}>{t('aktion.speichern')}</button>
      </form>
    {:else}
      <p class="quiet">{t(e.zustand === 'bewilligt' ? 'vw.an.bewilligt' : 'vw.an.abgelehnt')}</p>
    {/if}
{/snippet}

<section>
  {#if teil}<p class="crumbs"><a href="#/steuern/verwaltung">{t('vw.zurueck')}</a></p>{/if}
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
            {#if offeneZahlungen[0]}{t('vw.zahl.offen', { was: offeneZahlungen[0].bezeichnung, tag: datum(offeneZahlungen[0].faellig) })}{:else}{t('vw.zahl.ruhig')}{/if}
          </p>
        </div>
        <a class="btn" href="#/steuern/verwaltung/zahlungen">{t('vw.do.zahlungen')}</a>
      </li>
      <li>
        <div class="was">
          <a class="strong" href="#/steuern/jahresabschluss">{t('vw.gr.abschluss')}</a>
          <p class="quiet">{t('vw.ab.lead')}</p>
        </div>
        <a class="btn" href="#/steuern/jahresabschluss">{t('vw.do.abschluss')}</a>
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
      <ul class="rows kal">
        {#each kalender.eintraege as e (e.id)}
          <li data-testid="pflicht-{e.id}" class:aus={!!e.zurueckgelegt}>
            <div class="was">
              <span class="strong">{e.pflicht}</span>
              <p class="quiet">{[e.datum ? datum(e.datum) : e.hinweis, e.zurueckgelegt ? t('vw.kal.zurueck', { grund: e.zurueckgelegt }) : ''].filter(Boolean).join(' · ')}</p>
              {#if e.norm}<details><summary>{t('vw.kal.was')}</summary><p class="quiet">{e.norm}</p></details>{/if}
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
              {:else if !e.zurueckgelegt && grundFuer !== e.id}<button type="button" class="link quiet" onclick={() => ((grundFuer = e.id), (grund = ''))}>{t('vw.kal.nicht')}</button>{/if}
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
      <Naechster text={r.naechster_schritt} />
      <ul class="rows" data-testid="aus-rahmen">
        <li><span>{t('vw.aus.jue')}</span><span class="amount">{geld(r.jahresueberschuss)}</span></li>
        <li><span>{t('vw.aus.gv')}</span><span class="amount">{geld(r.gewinnvortrag)}</span></li>
        {#if Number(r.verlustvortrag)}<li><span>{t('vw.aus.vv')}</span><span class="amount">{geld(r.verlustvortrag)}</span></li>{/if}
        {#if Number(r.einstellung_gesetzliche_ruecklage)}<li data-testid="aus-ruecklage"><span use:tip={t('vw.aus.rl.tip')}>{t('vw.aus.rl')}</span><span class="amount">−{geld(r.einstellung_gesetzliche_ruecklage)}</span></li>{/if}
        <li><span class="strong">{t('vw.aus.verf')}</span><span class="amount strong">{geld(r.verfuegbar)}</span></li>
        <li><span>{t('vw.aus.ek')} · {t('vw.aus.sk')}</span><span class="amount">{geld(r.eigenkapital)} · {geld(r.stammkapital)}</span></li>
        <li><span>{t('vw.aus.frist')}</span><span>{datum(r.frist_des_beschlusses)}</span></li>
        <li><span>{t('vw.aus.bank')} · {t('vw.aus.steuern')}</span><span class="amount">{geld(r.bankguthaben)} · {geld(r.steuern_offen)}</span></li>
      </ul>
      <ul class="hinweise">{#each r.fragen as f}<li class="quiet">{f}</li>{/each}</ul>
      <form class="inline-form" onsubmit={beschliessen}>
        <label class="field"><span>{t('vw.aus.betrag')}</span><input inputmode="decimal" bind:value={aus.betrag} required /></label>
        <label class="field"><span>{t('vw.aus.am')}</span><input type="date" bind:value={aus.beschluss_am} required /></label>
        <label class="field"><span use:tip={t('vw.aus.tag.tip')}>{t('vw.aus.tag')}</span><input type="date" bind:value={aus.auszahlungstag} /></label>
        {#each ges as g, n (n)}
          <label class="field"><span>{t('vw.aus.ges')} {ges.length > 1 ? n + 1 : ''}</span><input bind:value={g.name} required /></label>
          <label class="field"><span>{t('vw.aus.anteil')}</span><input inputmode="decimal" bind:value={g.anteil_prozent} required /></label>
        {/each}
        <button type="button" class="link quiet" onclick={() => ges.push({ name: '', anteil_prozent: '' })}>+ {t('vw.aus.ges')}</button>
        <button class="btn primary" disabled={busy}>{t('vw.aus.vorbereiten')}</button>
      </form>
    {/if}
  {:else if teil === 'ausschuettung' && id}
    {#if beschluss}
      {@const b = beschluss}
      <h2 class="titel">{t('vw.aus.titel', { jahr: b.geschaeftsjahr })}</h2>
      <Naechster text={b.naechster_schritt} />
      <ul class="rows">
        <li><span>{t('vw.aus.betrag')}</span><span class="amount">{geld(b.betrag)}</span></li>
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
      {:else if !b.gebucht}
        <p class="quiet">{t('vw.aus.unterschrieben')} · {datum(b.unterschrieben_am)}</p>
        <div class="inline-form">
          {#if konten.length > 1}<label class="field"><span>{t('vw.aus.konto')}</span><select bind:value={konto}>{#each konten as k (k.bankkonto_id)}<option value={k.bankkonto_id}>{k.name}</option>{/each}</select></label>{/if}
          <button type="button" class="btn primary" disabled={busy || !konto} onclick={ausBuchen}>{t('vw.aus.buchen')}</button>
        </div>
      {/if}
    {/if}
  {:else if teil === 'gruendung'}
    <h2 class="titel">{t('vw.gr.gruendung')}</h2>
    <p class="lead">{t('vw.gruendung.lead')}</p>
    {#if gruendung}
      <form class="inline-form" onsubmit={gruendungSetzen}>
        {#each ['beurkundung', 'eintragung', 'beginn'] as const as k}
          <label class="field"><span>{t(`vw.gruendung.${k}` as Key)}</span><input type="date" value={gruendung.tage[k] ?? ''} oninput={(e) => (gt[k] = e.currentTarget.value)} /></label>
        {/each}
        <button class="btn" class:primary={!gruendung.in_gruendung} disabled={busy}>{t('aktion.speichern')}</button>
      </form>
      {#if gruendung.in_gruendung}
        <ul class="rows" data-testid="gruendung-schritte">
          {#each gruendung.schritte as x (x.aufgabe)}
            <li><span>{x.aufgabe}</span><span>{#if x.spaetestens}{t('vw.ab.bis')} {datum(x.spaetestens)}{:else if x.datum}{datum(x.datum)}{/if}{#if x.art}{' · '}{x.art}{/if}</span></li>
          {/each}
        </ul>
        <p class="quiet">{gruendung.methode}</p>
        <p class="actions left"><button type="button" class="btn" disabled={busy} onclick={() => tun(() => command('gruendung.abschliessen', {}), t('toast.gespeichert'))}>{t('vw.gruendung.fertig')}</button></p>
      {/if}
    {/if}
  {:else if teil === 'post' && !id}
    <h2 class="titel">{t('vw.post.titel')}</h2>
    <p><button type="button" class="btn primary" aria-expanded={formAuf} onclick={() => (formAuf = !formAuf)}>{t('vw.post.erfassen')}</button></p>
    {#if formAuf}
      <form class="inline-form" onsubmit={erfassen}>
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
              <a class="strong" href={`#/steuern/verwaltung/post/${b.id}`}>{st(b.steuerart)} {b.jahr} · {t(`vw.art.${b.art}` as Key)}</a>
              <p class="quiet">{datum(b.datum)}{#if b.frist_bis && !b.bestaetigt}{' · '}{t('vw.frist', { tag: datum(b.frist_bis) })}{/if}</p>
            </div>
            <span class="status" class:an={b.bestaetigt}>{b.bestaetigt ? t('vw.bestaetigt') : b.naechster_schritt}</span>
          </li>
        {/each}
      </ul>
    {:else}
      <p class="quiet">{t('vw.post.leer')}</p>
    {/if}
  {:else if teil === 'post' && bescheid && s[4] === 'einspruch'}
    <h2 class="titel">{t('vw.einspruch')} · {st(bescheid.steuerart)} {bescheid.jahr}</h2>
    {#if bescheid.einspruchsfrist}<p>{t('vw.frist', { tag: datum(bescheid.einspruchsfrist.fristende) })}</p>{/if}
    {#if einspruch}
      {#if einspruch.zustand === 'vorbereitet'}
        <form class="inline-form block" onsubmit={einspruchSpeichern}>
          {#each OFFEN as k}<label class="field"><span use:tip={t('vw.wege.fall')}>{k}</span><textarea rows="3" bind:value={ergaenzt[k]}></textarea></label>{/each}
          <button class="btn" disabled={busy}>{t('aktion.speichern')}</button>
        </form>
      {/if}
      {@render einreichungAnsicht(einspruch, t('vw.einspruch.formular'))}
    {/if}
  {:else if teil === 'post' && bescheid}
    {@const b = bescheid}
    <h2 class="titel">{st(b.steuerart)} {b.jahr} · {t(`vw.art.${b.art}` as Key)}</h2>
    {#if !b.bestaetigt}<Naechster text={b.naechster_schritt} />{/if}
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
      <div class="table">
        <table aria-label={t('vw.vergleich')}>
          <thead><tr><th scope="col"></th><th scope="col" class="num">{t('vw.erklaert')}</th><th scope="col" class="num">{t('vw.bescheid')}</th><th scope="col" class="num">{t('vw.abweichung')}</th></tr></thead>
          <tbody>
            {#each b.verglichen as z (z.bezeichnung)}
              <tr><td class="first">{z.bezeichnung}</td><td class="num" data-label={t('vw.erklaert')}>{geld(z.erklaert)}</td><td class="num" data-label={t('vw.bescheid')}>{geld(z.bescheid)}</td><td class="num" data-label={t('vw.abweichung')}>{Number(z.abweichung) ? geld(z.abweichung) : '–'}</td></tr>
            {/each}
          </tbody>
        </table>
      </div>
      {#if !b.abweichungen.length}<p class="quiet">{t('vw.keine_abweichung')}</p>{/if}
    {:else}
      <p class="quiet">{t('vw.vergleich.leer')}</p>
    {/if}
    {#if b.zahlungen.length}
      <ul class="rows">{#each b.zahlungen as z (z.bezeichnung + z.faellig)}<li><span>{z.bezeichnung}</span><span>{geld(z.betrag)}{#if z.faellig}{' · '}{datum(z.faellig)}{/if}</span></li>{/each}</ul>
    {/if}
    <details><summary>{t('vw.wege')}</summary><ul>{#each b.wege as w}<li>{w}</li>{/each}</ul><p class="quiet">{t('vw.wege.fall')}</p></details>
    <p class="actions left">
      {#if !b.bestaetigt && !b.einspruch_id}<button class="btn primary" disabled={busy} onclick={() => tun(() => command('bescheid.bestaetigen', { id: b.id }), t('toast.gespeichert'))}>{t('vw.passt')}</button>{/if}
      {#if b.einspruch_id}<a class="btn primary" href={`#/steuern/verwaltung/post/${b.id}/einspruch`}>{t('vw.einspruch.oeffnen')}</a>{:else}<button class="btn" disabled={busy} onclick={() => tun(async () => { await command('einspruch.vorbereiten', { bescheid_id: b.id }); location.hash = `#/steuern/verwaltung/post/${b.id}/einspruch` }, t('vw.einspruch.da'))}>{t('vw.einspruch')}</button>{/if}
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
              <span class="strong">{z.bezeichnung}</span>
              <p class="quiet">{z.faellig ? datum(z.faellig) : ''} · {t('vw.zahl.empfaenger')} {z.empfaenger} · <span use:tip={t('vw.zahl.zweck')}>{z.verwendungszweck}</span>{#if z.solidaritaetszuschlag}{' · '}{t('vw.zahl.soli', { b: geld(z.solidaritaetszuschlag) })}{/if}</p>
            </div>
            <div class="tun">
              <span class="amount">{z.betrag ? geld(z.betrag) : t('vw.zahl.ohne_betrag')}</span>
              {#if z.zustand === 'bezahlt'}<span class="quiet">{t('vw.zahl.bezahlt_am', { tag: datum(z.gezahlt_am) })}{#if z.bankumsatz_id}{' · '}{t('vw.zahl.bank')}{:else if z.buchung_id}{' · '}{t('vw.zahl.gebucht')}{/if}</span>
                {#if z.kandidat}<button type="button" class="btn primary" disabled={busy} use:tip={t('vw.zahl.abgleichen.tip')} onclick={() => abgleichen(z.schluessel, z.kandidat!, false)}>{t('vw.zahl.abgleichen')}</button>{/if}
              {:else if z.betrag}
                {#if offenFuer === z.schluessel}
                  <form class="inline-form" onsubmit={(e) => (e.preventDefault(), z.kandidat ? abgleichen(z.schluessel, z.kandidat, true) : vermerken(z.schluessel))}>
                    <label class="field"><span>{t('vw.zahl.am')}</span><input type="date" bind:value={bezahlt[z.schluessel]} required /></label>
                    {#if !z.kandidat && konten.length > 1}<label class="field"><span>{t('vw.zahl.konto')}</span><select bind:value={konto}>{#each konten as k (k.bankkonto_id)}<option value={k.bankkonto_id}>{k.name}</option>{/each}</select></label>{/if}
                    <button class="btn primary" disabled={busy}>{z.kandidat ? t('vw.zahl.abgleichen') : t('aktion.speichern')}</button>
                  </form>
                {:else if z.kandidat}<button type="button" class="btn primary" use:tip={t('vw.zahl.abgleichen.tip')} onclick={() => ((offenFuer = z.schluessel), (bezahlt[z.schluessel] = z.kandidat_datum ?? heute()))}>{t('vw.zahl.abgleichen')}</button>
                {:else}<button type="button" class="btn" onclick={() => ((offenFuer = z.schluessel), (bezahlt[z.schluessel] = heute()))}>{t('vw.zahl.bezahlt')}</button>{/if}
              {/if}
            </div>
          </li>
        {/each}
      </ul>
    {:else}
      <p class="quiet">{t('vw.zahl.leer')}</p>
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
            <li><div class="was"><a class="strong" href={`#/steuern/verwaltung/antraege/${ROUTE[x.formular]}?e=${x.id}`}>{k?.name ?? x.formular}</a></div><span class="status" class:an={x.zustand === 'bewilligt'}>{t(`vw.an.st.${x.zustand}` as Key)}</span></li>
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
          {#if id === 'bank'}<label class="field"><span>{t('vw.zahl.konto')}</span><select bind:value={konto}>{#each konten as b (b.bankkonto_id)}<option value={b.bankkonto_id}>{b.name}</option>{/each}</select></label>{/if}
          {#if id === 'adresse'}
            <label class="field"><span>{t('vw.an.anschrift')}</span><input bind:value={af.anschrift} required /></label>
            <label class="field"><span>{t('vw.an.ab')}</span><input type="date" bind:value={af.ereignis_am} required /></label>
            <label class="check"><input type="checkbox" bind:checked={sitz} /> <span>{t('vw.an.sitz')}</span></label>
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
      <Naechster text={dfv.naechster_schritt} />
      <p>{dfv.art === 'monatlich' ? t('vw.dfv.monatlich') : t('vw.dfv.quartal')}</p>
      <ul class="rows">
        <li><span>{t('vw.dfv.gilt_ab')}</span><span>{datum(dfv.gilt_ab)}</span></li>
        <li><span>{t('vw.dfv.bis')}</span><span>{datum(dfv.bis)}</span></li>
        {#if dfv.sondervorauszahlung}
          <li data-testid="kz38">
            <span>{t('vw.dfv.kz38')}{#if dfv.sondervorauszahlung.bemessungsgrundlage}<span class="quiet block">{t('vw.dfv.basis', { b: geld(dfv.sondervorauszahlung.bemessungsgrundlage) })}</span>{/if}</span>
            <span class="amount">{geld(dfv.sondervorauszahlung.kz38)}</span>
          </li>
        {/if}
      </ul>
      {#if dfv.erlaeuterung}<details open><summary>{t('vw.dfv.erlaeuterung')}</summary><p>{dfv.erlaeuterung}</p></details>{/if}
      {#if dfv.zustand === 'entwurf'}
        <label class="check"><input type="checkbox" bind:checked={geprueft} /> {t('vw.dfv.geprueft')}</label>
        <p class="actions left">
          <button class="btn primary" disabled={busy || !geprueft} onclick={() => tun(() => command('dauerfristverlaengerung.freigeben', { jahr: dfvJahr, eingaben: eingaben(), hash: dfv!.stand_hash, geprueft: true }), t('toast.gespeichert'))}>{t('vw.dfv.freigeben')}</button>
        </p>
      {:else if dfv.zustand === 'freigegeben'}
        <p class="actions left"><button class="btn primary" disabled={busy} onclick={() => tun(async () => (blatt = (await command('dauerfristverlaengerung.uebermitteln', { jahr: dfvJahr })).eingabeblatt as [string, string][]))}>{t('vw.dfv.eintragen')}</button></p>
        {#if blatt}
          <ul class="rows">{#each blatt as [k, v]}<li><span>{k}</span><span class="strong">{v}</span></li>{/each}</ul>
          <form class="inline-form" onsubmit={(e) => (e.preventDefault(), tun(() => command('dauerfristverlaengerung.als_uebermittelt_vermerken', { jahr: dfvJahr, transferticket: ticket }), t('toast.gespeichert')))}>
            <label class="field"><span>{t('vw.dfv.ticket')}</span><input bind:value={ticket} required /></label>
            <button class="btn primary" disabled={busy}>{t('vw.dfv.vermerken')}</button>
          </form>
        {/if}
      {:else if dfv.zustand === 'uebermittelt'}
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
    {#if !dfv || dfv.zustand === 'entwurf'}
      <p class="actions left"><button type="button" class="btn" aria-expanded={externAuf} onclick={() => (externAuf = !externAuf)}>{t('vw.dfv.extern')}</button></p>
      {#if externAuf}
        <form class="inline-form" onsubmit={(e) => (e.preventDefault(), tun(() => command('dauerfristverlaengerung.extern_erfassen', { jahr: dfvJahr, uebermittelt_am: externAm, transferticket: ticket, ...(externKz38.trim() ? { kz38: typedNumber(externKz38) } : {}) }), t('toast.gespeichert')).then(() => (externAuf = false)))}>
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
</style>
