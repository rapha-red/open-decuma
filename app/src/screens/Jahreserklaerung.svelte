<script lang="ts">
  // One yearly return as a Meldung (Umsatzsteuererklärung, Körperschaft- and Gewerbesteuererklärung,
  // Einnahmenüberschussrechnung, E-Bilanz): state, Frist and "Nächster Schritt"; what only the person
  // knows (Angaben) with their question; the points that depend on the case (Markierungen: shown,
  // never computed); the lines of the scheme with where each value comes from; the result closes the
  // table. The Umsatzsteuererklärung adds the Abstimmung with the Voranmeldungen.
  import { t, datum } from '../lib/i18n.svelte'
  import { geld, typedNumber } from '../lib/buch'
  import { jahrMeldung, ohneFormular, sichtLesen, angabeSetzen, einkunftsart, prozent, JANEIN, auswahl, type Sicht } from '../lib/jahr'
  import { zustandText, zustandKlasse } from '../lib/steuern'
  import type { Key } from '../lib/strings'
  import Naechster from '../lib/Naechster.svelte'
  import Refusal from '../lib/Refusal.svelte'
  import Crumbs from '../lib/Crumbs.svelte'
  import Warnungen from '../lib/Warnungen.svelte'
  import Icon from '../lib/Icon.svelte'
  import { command, query } from '../lib/api'
  import { toast } from '../lib/toast.svelte'
  import { speichern } from '../lib/liste'
  import HomeOfficeDays from '../lib/HomeOfficeDays.svelte'

  let { id }: { id: string } = $props()
  const j = $derived(jahrMeldung(id))
  let m = $state<Sicht | null>(null)
  let error = $state<unknown>(null)
  async function laden() {
    if (!j) return
    try {
      m = await sichtLesen(j.art, j.jahr)
      error = null
    } catch (e) {
      error = e
    }
  }
  $effect(() => {
    void id
    laden()
  })

  const titel = $derived(j ? t(`je.titel.${j.art}` as Key, { jahr: j.jahr }) : id)
  const wartet = $derived(m?.zustand === 'wartet_auf_jahresabschluss' || m?.zustand === 'nicht_erzeugt')
  const zustand = $derived(wartet ? t(m?.zustand === 'nicht_erzeugt' ? 'je.zustand.nicht_erzeugt' : 'je.zustand.wartet') : zustandText(m?.zustand as never, m && !m.rueckfragen.length && !m.offen.length && !m.nichtUnterstuetzt ? 'freigeben' : undefined))
  const klasse = $derived(wartet ? 'attn' : zustandKlasse(m?.zustand as never, m && !m.rueckfragen.length && !m.offen.length && !m.nichtUnterstuetzt ? 'freigeben' : undefined))
  const cta = $derived(m?.zustand === 'uebermittelt' ? 'je.cta.protokoll' : m?.zustand === 'freigegeben' ? 'je.cta.ticket' : m?.zustand === 'berichtigung_noetig' ? 'je.cta.again' : 'je.cta')
  // A line without a value while the question it depends on is open reads "Noch offen", never "entfällt"
  // (the Feststellung: the Messbetrag and the Gewerbesteuer wait for the question messbetrag).
  const offen = (k: string) => !!m?.rueckfragen.some((q) => k === q.schluessel || k.endsWith(`.${q.schluessel}`) || (q.schluessel === 'messbetrag' && k.endsWith('.gewerbesteuer')))
  const zahl = (z: { schluessel: string; nr: number | null; wert: string | null }) => (z.wert === null ? t(offen(z.schluessel) ? 'wert.offen' : 'je.ohne_wert') : prozent(z) ? t('je.prozent', { wert: z.wert.replace('.', ',') }) : einkunftsart(j!.art, z) ? t(`je.euer.art.${einkunftsart(j!.art, z)}` as Key) : geld(z.wert))
  const ergebnisText = $derived(!m || m.abschluss === null ? '' : t(m.art === 'euer' ? 'je.abschluss.gewinn' : Number(m.abschluss) < 0 ? 'je.abschluss.erstattung' : 'je.abschluss.zahlen'))
  const ergebnis = $derived(m && m.abschluss !== null ? geld(m.art === 'euer' ? m.abschluss : m.abschluss.replace('-', '')) : '')
  const frist = $derived(m?.frist ? t('je.frist', { name: m.fristName || t('je.frist.ust'), datum: datum(m.frist) }) : '')
  /** The E-Bilanz lists every position of the taxonomy; the ones without a value (NIL) stay behind a switch. */
  let alle = $state(false)
  const sichtbar = $derived(!m ? [] : !!j && ohneFormular(j.art) && !alle ? m.zeilen.filter((z) => z.wert !== null) : m.zeilen)
  const ohneWert = $derived(m ? m.zeilen.length - m.zeilen.filter((z) => z.wert !== null).length : 0)
  const blockiert = $derived(wartet || !!m?.nichtUnterstuetzt)
  /** The data file of the E-Bilanz for a program with the official interface: once no question is open. */
  const mitDatei = $derived(!!j && ohneFormular(j.art) && !!m && !blockiert && !m.rueckfragen.length)
  async function datei() {
    error = null
    try {
      const d = j!.art === 'eroeffnungsbilanz' ? await query('opening_balance_sheet.export_ebilanz', {}) : await query('ebilanz.file', { year: j!.jahr })
      speichern(new Blob([d.content], { type: d.media_type }), d.file_name)
    } catch (e) {
      error = e
    }
  }

  // § 141 AO: the day the Finanzamt announced its notice; from the following year no EÜR.
  let mitteilung = $state('')
  let gespeichert = $state(false)
  let betriebId = $state('')
  let personId = $state('')
  $effect(() => {
    if (j?.art !== 'euer') return
    query('mandant.get', {}).then(
      (ml) => {
        const b = ml.betriebe[0]
        betriebId = b?.id ?? ''
        personId = b?.person_id ?? ''
        mitteilung = b?.buchfuehrungspflicht_mitteilung_am ?? ''
        gespeichert = !!mitteilung
      },
      () => {},
    )
  })
  const grenze = $derived(gespeichert || !!m?.warnungen.some((w) => w.code === 'buchfuehrungsgrenze_ueberschritten'))
  async function mitteilungSpeichern(e: SubmitEvent) {
    e.preventDefault()
    error = null
    try {
      await command('betrieb.set_buchfuehrungspflicht_notice', { betrieb_id: betriebId, mitteilung_am: mitteilung || null })
      gespeichert = !!mitteilung
      toast(t('toast.gespeichert'))
    } catch (err) {
      error = err
    }
  }

  /** Home office or car: the first question shown before anything is recorded. */
  let weitere = $state<'' | 'home' | 'car'>('')
  // An Angabe: an amount or a value; a yes/no question as two buttons.
  let eingaben = $state<Record<string, { wert: string; grund: string }>>({})
  let busy = $state(false)
  const feld = (k: string) => eingaben[k] ?? { wert: '', grund: '' }
  const eintragen = (k: string, f: 'wert' | 'grund', v: string) => (eingaben[k] = { ...feld(k), [f]: v })
  async function setzen(k: string, wert: unknown) {
    if (!j || !m) return
    // A German amount ("0,00", "1.234,56") goes to the API as its decimal string.
    if (typeof wert === 'string' && /\d[.,]\d/.test(wert)) wert = typedNumber(wert)
    busy = true
    error = null
    try {
      await angabeSetzen(j.art, j.jahr, k, wertVon(k, wert), feld(k).grund.trim() || t('je.angabe.standard'))
      delete eingaben[k]
      weitere = ''
      await laden()
    } catch (e) {
      error = e
    } finally {
      busy = false
    }
  }

  // Feststellungserklärung: the key per Gesellschafter with its origin and Vorab; whom a payment
  // went to and what it is.
  let anteile = $state<Record<string, string>>({})
  let vorab = $state<Record<string, string>>({})
  let herkunft = $state('gesellschaftsvertrag')
  let zahlungAn = $state<Record<string, string>>({})
  let einordnung = $state<Record<string, string>>({})
  const HERKUNFT = ['gesellschaftsvertrag', 'beitragswerte', 'gleiche_anteile_bestaetigt']
  const EINORDNUNG = ['sonderverguetung', 'vorabverguetung', 'entnahme']
  const zahlen = (r: Record<string, string>) => Object.fromEntries(Object.entries(r).filter(([, v]) => v?.trim()).map(([k, v]) => [k, typedNumber(v.trim())]))
  // The private use of the car, booked per month (car.post_private_use, #230).
  async function kfzBuchen() {
    busy = true
    error = null
    try {
      const r = await command('car.post_private_use' as never, { year: j!.jahr } as never) as { posted: unknown[]; cancelled: unknown[]; unchanged: unknown[] }
      toast(t('kfz.gebucht', { n: r.posted.length, s: r.cancelled.length, u: r.unchanged.length }))
      await laden()
    } catch (e) {
      error = e
    } finally {
      busy = false
    }
  }
  function wertVon(k: string, wert: unknown): unknown {
    if (k === 'gewinnverteilung') return { origin: herkunft, shares: zahlen(anteile), vorab: zahlen(vorab) }
    if (k.startsWith('zahlung.')) return { gesellschafter_id: zahlungAn[k], classification: einordnung[k] }
    return wert
  }
</script>

<section class="page">
  <Crumbs trail={[[t('nav.steuern'), '#/steuern/meldungen']]} current={titel} />
  <Refusal {error} />
  {#if m && j}
    <header class="kopf">
      <span class="status {klasse}" data-testid="zustand">{zustand}</span>
      <h2>{titel}</h2>
      {#if frist}<p class="small quiet" data-testid="frist">{frist}</p>{/if}
    </header>

    <Naechster text={m.naechster} attn={m.zustand !== 'uebermittelt'} />
    {#if m.berichtigung}<p class="note attn">{t('je.berichtigung')}</p>{/if}
    {#if m.nichtUnterstuetzt}<p class="note attn" data-testid="nicht-unterstuetzt">{m.nichtUnterstuetzt}</p>{/if}
    <Warnungen warnungen={m.warnungen} />
    {#if grenze}
      <form class="felder" data-testid="mitteilung" onsubmit={mitteilungSpeichern}>
        <label class="field"><span title={t('euer.mitteilung.tip')}>{t('euer.mitteilung')}</span><input type="date" bind:value={mitteilung} /></label>
        <button class="btn">{t('euer.mitteilung.speichern')}</button>
      </form>
    {/if}
    {#if m.ausgelassen.length}<p class="note" data-testid="ausgelassen">{t('je.ust.ausgelassen', { kennzahlen: m.ausgelassen.join(', ') })}</p>{/if}

    {#if j.art === 'ust'}
      <section class="block" data-testid="abstimmung">
        <h3 class="label">{t('je.abstimmung')}</h3>
        {#if m.offen.length}<p class="note attn">{t('je.abstimmung.offen', { zeitraeume: m.offen.join(', ') })}</p>{/if}
        {#each m.differenzen as d (d.period + d.feld)}<p class="note attn small">{t('je.abstimmung.differenz', { zeitraum: d.period, feld: d.feld, gemeldet: geld(d.gemeldet), buecher: geld(d.buecher) })}</p>{/each}
        {#each m.zm as d (d.period)}<p class="note attn small">{t('je.abstimmung.zm', { zeitraum: d.period, gemeldet: geld(d.gemeldet), buecher: geld(d.buecher) })}</p>{/each}
        {#if !m.offen.length && !m.differenzen.length && !m.zm.length}<p class="status an">{t('je.abstimmung.ok')}</p>{/if}
      </section>
    {/if}

    {#if m.rueckfragen.length}
      <section class="block" data-testid="rueckfragen">
        <h3 class="label">{t('je.rueckfragen')}</h3>
        <p class="small quiet">{t('je.rueckfragen.text')}</p>
        {#each m.rueckfragen as q (q.schluessel)}
          {#if q.schluessel === 'home_office_days'}
            <div class="frage">
              <p><strong>{q.frage}</strong> <span class="quiet small">{q.norm}</span></p>
              {#if personId}<HomeOfficeDays person={personId} jahr={j.jahr} onsaved={laden} />{/if}
            </div>
          {:else}
          <form class="frage" onsubmit={(e) => (e.preventDefault(), setzen(q.schluessel, feld(q.schluessel).wert.trim()))}>
            <p><strong>{q.frage}</strong> <span class="quiet small">{q.norm}</span></p>
            {#if q.schluessel === 'gewinnverteilung'}
              <div class="felder" data-testid="gewinnverteilung">
                {#each m.gesellschafter as g (g.gesellschafter_id)}
                  <label class="field"><span>{t('je.fe.anteil', { name: g.name })}</span><input class="mono" inputmode="decimal" autocomplete="off" bind:value={anteile[g.gesellschafter_id]} required /></label>
                  <label class="field"><span>{t('je.fe.vorab', { name: g.name })}</span><input class="mono" inputmode="decimal" autocomplete="off" bind:value={vorab[g.gesellschafter_id]} /></label>
                {/each}
                <label class="field"><span>{t('je.fe.herkunft')}</span><select bind:value={herkunft}>{#each HERKUNFT as h (h)}<option value={h}>{t(`je.fe.herkunft.${h}` as Key)}</option>{/each}</select></label>
                <button class="btn" disabled={busy}>{t('je.angabe.setzen')}</button>
              </div>
            {:else if q.schluessel.startsWith('zahlung.')}
              <div class="felder">
                <label class="field"><span>{t('je.fe.an')}</span><select bind:value={zahlungAn[q.schluessel]} required><option value=""></option>{#each m.gesellschafter as g (g.gesellschafter_id)}<option value={g.gesellschafter_id}>{g.name}</option>{/each}</select></label>
                <label class="field"><span>{t('je.fe.einordnung')}</span><select bind:value={einordnung[q.schluessel]} required><option value=""></option>{#each EINORDNUNG as x (x)}<option value={x}>{t(`je.fe.einordnung.${x}` as Key)}</option>{/each}</select></label>
                <button class="btn" disabled={busy}>{t('je.angabe.setzen')}</button>
              </div>
            {:else if q.schluessel === 'messbetrag'}
              <!-- Three answers to one question: the Bescheid, the Messbetrag, or a Gewerbeertrag up to the Freibetrag. -->
              <div class="actions left"><a class="btn" href="#/steuern/verwaltung/post">{t('je.fe.bescheid')}</a></div>
              {#each ['messbetrag', 'gewerbeertrag'] as k (k)}
                <div class="felder" data-testid={'antwort-' + k}>
                  <label class="field"><span>{t(`je.fe.${k}` as Key)}</span><input class="mono" inputmode="decimal" autocomplete="off" value={feld(k).wert} oninput={(e) => eintragen(k, 'wert', e.currentTarget.value)} /></label>
                  <button type="button" class="btn" disabled={busy || !feld(k).wert.trim()} onclick={() => setzen(k, feld(k).wert.trim())}>{t('je.angabe.setzen')}</button>
                </div>
              {/each}
            {:else if q.schluessel === 'messbescheid' || q.schluessel === 'gewerbesteuerbescheid'}
              <div class="actions left"><a class="btn" href="#/steuern/verwaltung/post">{t('je.fe.bescheid')}</a></div>
            {:else if JANEIN.includes(q.schluessel)}
              <div class="actions left">
                <button type="button" class="btn" disabled={busy} onclick={() => setzen(q.schluessel, true)}>{t('je.angabe.ja')}</button>
                <button type="button" class="btn" disabled={busy} onclick={() => setzen(q.schluessel, false)}>{t('je.angabe.nein')}</button>
              </div>
            {:else if auswahl(q.schluessel)}
              <div class="actions left wrap">
                {#each auswahl(q.schluessel) ?? [] as w (w)}<button type="button" class="btn" disabled={busy} onclick={() => setzen(q.schluessel, w)}>{t(`je.wahl.${w}` as Key)}</button>{/each}
              </div>
              {#if q.schluessel.startsWith('home_office.center')}
                <div class="felder">
                  <label class="field"><span>{t('je.wahl.oder')}</span><input type="date" value={feld(q.schluessel).wert} oninput={(e) => eintragen(q.schluessel, 'wert', e.currentTarget.value)} /></label>
                  <button class="btn" disabled={busy || !feld(q.schluessel).wert}>{t('je.angabe.setzen')}</button>
                </div>
              {/if}
            {:else if q.schluessel.startsWith('car.acquired')}
              <div class="felder">
                <label class="field"><span>{t('je.angabe.datum')}</span><input type="date" value={feld(q.schluessel).wert} oninput={(e) => eintragen(q.schluessel, 'wert', e.currentTarget.value)} required /></label>
                <button class="btn" disabled={busy}>{t('je.angabe.setzen')}</button>
              </div>
            {:else if q.schluessel === 'beteiligungen'}
              <div class="actions left"><button type="button" class="btn" disabled={busy} onclick={() => setzen(q.schluessel, [])}>{t('je.angabe.keine')}</button></div>
              <p class="small quiet">{t('je.angabe.liste')}</p>
            {:else}
              <div class="felder">
                <label class="field"><span>{t(q.schluessel.endsWith('.days') ? 'je.angabe.tage' : 'je.angabe.wert')}</span><input class="mono" inputmode={q.schluessel.endsWith('.days') ? 'numeric' : 'decimal'} autocomplete="off" value={feld(q.schluessel).wert} oninput={(e) => eintragen(q.schluessel, 'wert', e.currentTarget.value)} required /></label>
                <label class="field"><span>{t('je.angabe.grund')}</span><input autocomplete="off" placeholder={t('je.angabe.grund.ph')} value={feld(q.schluessel).grund} oninput={(e) => eintragen(q.schluessel, 'grund', e.currentTarget.value)} required /></label>
                <button class="btn" disabled={busy}>{t('je.angabe.setzen')}</button>
              </div>
            {/if}
          </form>
          {/if}
        {/each}
      </section>
    {/if}

    {#if j.art === 'euer' && m.kfzBuchung}
      <section class="block" data-testid="kfz-buchung">
        <h3 class="label">{t('kfz.titel')}</h3>
        <p class="small quiet">{t('kfz.text')}</p>
        {#if m.kfzBuchung.question}
          <p><strong>{m.kfzBuchung.question}</strong></p>
          {#if m.kfzBuchung.key === 'car.acquired_with_vorsteuer'}
            <div class="actions left">
              <button type="button" class="btn" disabled={busy} onclick={() => setzen('car.acquired_with_vorsteuer', true)}>{t('je.angabe.ja')}</button>
              <button type="button" class="btn" disabled={busy} onclick={() => setzen('car.acquired_with_vorsteuer', false)}>{t('je.angabe.nein')}</button>
            </div>
          {/if}
        {:else}
          <div class="actions left"><button type="button" class="btn" disabled={busy} onclick={kfzBuchen}>{t('kfz.buchen')}</button></div>
        {/if}
      </section>
    {/if}

    {#if j.art === 'euer' && !blockiert && m.zustand !== 'uebermittelt'}
      <section class="block" data-testid="euer-weitere">
        <h3 class="label">{t('je.euer.weitere')}</h3>
        <p class="small quiet">{t('je.euer.weitere.text')}</p>
        <div class="actions left wrap">
          <button type="button" class="btn" aria-pressed={weitere === 'home'} onclick={() => (weitere = 'home')}>{t('je.euer.homeoffice')}</button>
          <button type="button" class="btn" aria-pressed={weitere === 'car'} onclick={() => (weitere = 'car')}>{t('je.euer.auto')}</button>
        </div>
        {#if weitere === 'home'}
          <p id="raum-frage"><strong>{t('je.euer.raum')}</strong></p>
          <div class="actions left wrap" role="group" aria-labelledby="raum-frage" data-testid="home-office-room">
            {#each auswahl('home_office.room') ?? [] as w (w)}<button type="button" class="btn" disabled={busy} onclick={() => setzen('home_office.room', w)}>{t(`je.wahl.${w}` as Key)}</button>{/each}
          </div>
          {#if personId}
            <details class="ho-tage"><summary>{t('ho.titel')}</summary><HomeOfficeDays person={personId} jahr={j.jahr} onsaved={laden} /></details>
          {/if}
        {:else if weitere === 'car'}
          <form class="felder" onsubmit={(e) => (e.preventDefault(), setzen('car.business_use_percent', feld('car.business_use_percent').wert.trim()))}>
            <label class="field"><span>{t('je.euer.nutzung')}</span><input class="mono" inputmode="decimal" autocomplete="off" value={feld('car.business_use_percent').wert} oninput={(e) => eintragen('car.business_use_percent', 'wert', e.currentTarget.value)} required /></label>
            <button class="btn" disabled={busy}>{t('je.angabe.setzen')}</button>
          </form>
        {/if}
      </section>
    {/if}

    {#if m.markierungen.length}
      <section class="block" data-testid="markierungen">
        <h3 class="label">{t('je.marken')}</h3>
        <p class="small quiet">{t('je.marken.text')}</p>
        {#each m.markierungen as k (k.schluessel)}
          <div class="marke">
            <p><strong>{k.titel}</strong> <span class="quiet small">{k.norm}</span></p>
            {#if k.ausloeser.length}
              <p class="small quiet">{t('je.marken.ausloeser')}</p>
              <ul class="plain small">{#each k.ausloeser as a (a)}<li>{a}</li>{/each}</ul>
            {:else}
              <p class="small quiet">{t('je.marken.keine')}</p>
            {/if}
            {#if k.schluessel === 'verdeckte_gewinnausschuettung'}
              <form class="felder" onsubmit={(e) => (e.preventDefault(), setzen(k.schluessel, feld(k.schluessel).wert.trim()))}>
                <label class="field"><span>{t('je.marken.betrag')}</span><input class="mono" inputmode="decimal" autocomplete="off" value={feld(k.schluessel).wert} oninput={(e) => eintragen(k.schluessel, 'wert', e.currentTarget.value)} required /></label>
                <label class="field"><span>{t('je.angabe.grund')}</span><input autocomplete="off" value={feld(k.schluessel).grund} oninput={(e) => eintragen(k.schluessel, 'grund', e.currentTarget.value)} required /></label>
                <button class="btn" disabled={busy}>{t('je.angabe.setzen')}</button>
              </form>
            {/if}
          </div>
        {/each}
      </section>
    {/if}

    {#if m.kontrollen.length}
      <section class="block" data-testid="kontrollen">
        <h3 class="label">{t('je.eb.pruefungen')}</h3>
        <ul class="plain">{#each m.kontrollen as k (k.pruefung)}<li><span class="status {k.ok ? 'an' : 'attn'}">{t(k.ok ? 'je.eb.ok' : 'je.eb.abweichung')}</span> {t(`je.eb.pruefung.${k.pruefung}` as Key)}</li>{/each}</ul>
      </section>
    {/if}

    <div class="table">
      <table aria-label={titel}>
        <thead><tr><th scope="col" class="nr">{t('je.nr')}</th><th scope="col">{t('je.zeile')}</th><th scope="col" class="num">{t('je.betrag')}</th></tr></thead>
        <tbody>
          {#each sichtbar as z (z.schluessel)}
            <tr data-testid={'zeile-' + z.schluessel} class:summe={z.herkunft === 'rechenschritt'}>
              <td class="nr mono quiet">{z.kennzahl ? 'Kz ' + z.kennzahl : (z.nr ?? '')}</td>
              <td class="first">{z.text}{#if z.formularzeile}{' '}<span class="quiet small" data-testid="formularzeile">{z.formularzeile}</span>{/if}{#if j.art !== 'ust' && z.herkunft !== 'berechnet' && z.herkunft !== 'rechenschritt'}{' '}<span class="quiet small">{t(`je.herkunft.${z.herkunft}` as Key)}</span>{/if}</td>
              <td class="num amount">{zahl(z)}</td>
            </tr>
          {/each}
        </tbody>
        {#if m.abschluss !== null}
          <tfoot><tr class="ergebnis"><td></td><td>{ergebnisText}{#if j.art === 'ust' && m.offen.length}<br /><span class="small quiet" data-testid="ergebnis-vorlaeufig">{t('je.abschluss.vorlaeufig')}</span>{/if}</td><td class="num amount" data-testid="ergebnis">{ergebnis}</td></tr></tfoot>
        {/if}
      </table>
      {#if !m.zeilen.length}<p class="quiet">{t('je.leer')}</p>{/if}
      {#if ohneFormular(j.art) && ohneWert}<p class="small"><button type="button" class="link-btn" aria-pressed={alle} onclick={() => (alle = !alle)}>{t(alle ? 'je.eb.nil.aus' : 'je.eb.nil.an', { n: ohneWert })}</button></p>{/if}
    </div>

    <div class="actions left cta">
      {#if blockiert && m.zustand !== 'uebermittelt'}
        <button type="button" class="btn primary" disabled>{t(cta as Key)}</button>
      {:else}
        <a class="btn primary" href={`#/steuern/${id}/freigabe`}>{t(cta as Key)}</a>
      {/if}
      {#if mitDatei}<button type="button" class="btn" data-testid="ebilanz-datei" title={t('je.eb.datei.tip')} onclick={datei}><Icon name="runterladen" size={16} />{t('je.eb.datei')}</button>{/if}
    </div>
  {/if}
</section>

<style>
  .kopf {
    margin: var(--s3) 0 var(--s4);
  }
  .kopf h2 {
    margin: var(--s1) 0;
  }
  .block {
    margin: var(--s5) 0;
  }
  .label {
    margin: 0 0 var(--s2);
    padding-bottom: var(--s2);
    border-bottom: var(--hairline);
    font-size: var(--fs-md);
  }
  .frage,
  .marke {
    margin: var(--s3) 0;
  }
  .felder {
    display: flex;
    flex-wrap: wrap;
    gap: var(--s3);
    align-items: end;
  }
  .plain {
    list-style: none;
    padding: 0;
    margin: var(--s1) 0;
  }
  td.nr,
  th.nr {
    width: 4.5em;
  }
  .summe td,
  .ergebnis td {
    font-weight: var(--fw-semibold);
  }
  .cta {
    margin-top: var(--s5);
    align-items: center;
  }
  @media (max-width: 760px) {
    .felder > * {
      flex: 1 1 100%;
    }
    .cta {
      position: sticky;
      bottom: calc(56px + env(safe-area-inset-bottom));
      margin: var(--s5) calc(-1 * var(--s4)) 0;
      padding: var(--s3) var(--s4);
      background: var(--bg);
      border-top: var(--hairline);
    }
    .cta .btn {
      flex: 1;
      min-height: 48px;
    }
  }
</style>
