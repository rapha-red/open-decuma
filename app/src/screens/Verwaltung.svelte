<script lang="ts">
  // Verwaltung (Verwaltung 1, #134), a tab of Steuern: the overview with one next step per group,
  // Post vom Finanzamt (Bescheide with the Einspruchsfrist and the comparison), Zahlungen (the
  // payment plan) and the Antrag auf Dauerfristverlängerung (a Meldung: released by a person
  // with the second factor, filed by hand). Routes follow the prototype:
  // #/steuern/verwaltung, /post, /post/:id, /zahlungen, /antraege/dfv.
  import { command, query, type Schemas } from '../lib/api'
  import { t, datum } from '../lib/i18n.svelte'
  import { seg, route, setQuery } from '../lib/router.svelte'
  import { tip } from '../lib/tip'
  import { toast } from '../lib/toast.svelte'
  import { geld } from '../lib/buch'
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
    if (teil === '' || teil === 'abschluss') query('abschluss.offenlegung', { jahr: jahr - 1 }).then((r) => (abschluss = r), (e) => (error = e))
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

  // ---------- Jahresabschluss and further duties ----------
  let abschluss = $state<Schemas['Offenlegung'] | null>(null)
  let kalender = $state<Schemas['Kalender'] | null>(null)
  let schrittAm = $state<Record<string, string>>({ feststellung: heute(), offenlegung: heute() })
  let hinterlegt = $state(false)
  let grundFuer = $state('')
  let grund = $state('')
  const festhalten = (art: 'feststellung' | 'offenlegung') =>
    tun(() => command(`abschluss.${art}_erfassen`, { jahr: jahr - 1, am: schrittAm[art] || heute(), ...(art === 'offenlegung' ? { hinterlegt } : {}) }), t('toast.gespeichert'))
  const klasseSetzen = (groessenklasse: string) => tun(() => command('pflichten.angaben_setzen', { groessenklasse }), t('toast.gespeichert'))
  const zuruecklegen = (pflicht: string) => tun(() => command('pflicht.zuruecklegen', { pflicht, grund }), t('toast.gespeichert')).then(() => (grundFuer = ''))
  const aufnehmen = (pflicht: string) => tun(() => command('pflicht.aufnehmen', { pflicht }), t('toast.gespeichert'))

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
  const eingaben = () => (erwartet.trim() ? { erwartete_vorauszahlungen: erwartet.trim().replace(/\./g, '').replace(',', '.') } : {})
  $effect(() => {
    void neu
    if (teil !== 'antraege') return
    error = null
    query('dauerfristverlaengerung.lesen', { jahr: dfvJahr, eingaben: eingaben() }).then((r) => (dfv = r), (e) => ((dfv = null), (error = e)))
  })
</script>

<section>
  {#if teil}<p class="crumbs"><a href="#/steuern/verwaltung">{t('vw.zurueck')}</a></p>{/if}
  <Refusal {error} />

  {#if teil === ''}
    <p class="lead">{t('vw.lead')}</p>
    <ul class="rows gruppen">
      <li>
        <div class="was">
          <a class="strong" href="#/steuern/verwaltung/post">{t('vw.gr.post')}</a>
          <p class="quiet">{offenePost.length ? t('vw.post.offen', { n: offenePost.length }) : t('vw.post.ruhig')}</p>
        </div>
        <a class="btn" class:primary={offenePost.length > 0} href="#/steuern/verwaltung/post">{t('vw.oeffnen')}</a>
      </li>
      <li>
        <div class="was">
          <a class="strong" href="#/steuern/verwaltung/zahlungen">{t('vw.gr.zahlungen')}</a>
          <p class="quiet">
            {#if offeneZahlungen[0]}{t('vw.zahl.offen', { was: offeneZahlungen[0].bezeichnung, tag: datum(offeneZahlungen[0].faellig) })}{:else}{t('vw.zahl.ruhig')}{/if}
          </p>
        </div>
        <a class="btn" href="#/steuern/verwaltung/zahlungen">{t('vw.oeffnen')}</a>
      </li>
      <li>
        <div class="was">
          <a class="strong" href="#/steuern/verwaltung/abschluss">{t('vw.gr.abschluss')}</a>
          <p class="quiet">{abschluss?.naechster_schritt ?? ''}</p>
        </div>
        <a class="btn" href="#/steuern/verwaltung/abschluss">{t('vw.oeffnen')}</a>
      </li>
      <li>
        <div class="was">
          <a class="strong" href="#/steuern/verwaltung/antraege/dfv">{t('vw.gr.dfv')}</a>
          <p class="quiet">{t('vw.dfv.lead')}</p>
        </div>
        <a class="btn" href="#/steuern/verwaltung/antraege/dfv">{t('vw.oeffnen')}</a>
      </li>
    </ul>
    {#if kalender}
      <h2 class="titel" id="vw-kalender">{t('vw.kal', { jahr })}</h2>
      <ul class="rows kal">
        {#each kalender.eintraege as e (e.id)}
          <li data-testid="pflicht-{e.id}" class:aus={!!e.zurueckgelegt}>
            <div class="was">
              <span class="strong">{e.pflicht}</span>
              <p class="quiet">{#if e.datum}{datum(e.datum)}{:else if e.hinweis}{e.hinweis}{/if}{#if e.zurueckgelegt} · {t('vw.kal.zurueck', { grund: e.zurueckgelegt })}{/if}</p>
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
  {:else if teil === 'abschluss'}
    {#if abschluss}
      {@const a = abschluss}
      <h2 class="titel">{t('vw.ab.titel', { jahr: jahr - 1 })}</h2>
      <p class="lead">{t('vw.ab.lead')}</p>
      <Naechster text={a.naechster_schritt} />
      <ul class="rows">
        <li><span>{t('vw.ab.stichtag')}</span><span>{datum(a.abschlussstichtag)}</span></li>
        <li>
          <span use:tip={t('vw.ab.klasse.tip')}>{t('vw.ab.klasse')}</span>
          <select aria-label={t('vw.ab.klasse')} value={a.groessenklasse ?? ''} disabled={busy} onchange={(ev) => klasseSetzen(ev.currentTarget.value)}>
            {#if !a.groessenklasse}<option value="" disabled>{t('vw.ab.offen')}</option>{/if}
            {#each ['kleinst', 'klein', 'mittelgross', 'gross'] as k}<option value={k}>{t(`vw.ab.k.${k}` as Key)}</option>{/each}
          </select>
        </li>
      </ul>
      {#each ['feststellung', 'offenlegung'] as const as art}
        {@const am = art === 'feststellung' ? a.festgestellt_am : a.offengelegt_am}
        {@const bis = art === 'feststellung' ? a.fristen.feststellung : a.fristen.offenlegung}
        <h3 class="titel">{t(art === 'feststellung' ? 'vw.ab.fest' : 'vw.ab.ol')}</h3>
        <ul class="rows" data-testid="ab-{art}">
          <li><span>{t('vw.ab.bis')}</span><span class="strong">{datum(bis)}</span></li>
          {#if art === 'offenlegung' && a.umfang}<li><span>{t('vw.ab.was')}</span><span>{a.umfang.bestandteile.join(', ')} · {t('vw.ab.wo')}</span></li>{/if}
          <li>
            {#if am}<span class="quiet">{t('vw.ab.am', { tag: datum(am) })}{#if art === 'offenlegung' && a.hinterlegt} · {t('vw.ab.hinterlegt')}{/if}</span>
            {:else}
              <form class="inline-form" onsubmit={(ev) => (ev.preventDefault(), festhalten(art))}>
                <label class="field"><span>{t('vw.ab.tag')}</span><input type="date" bind:value={schrittAm[art]} required /></label>
                {#if art === 'offenlegung' && a.umfang?.hinterlegung_waehlbar}<label class="check"><input type="checkbox" bind:checked={hinterlegt} /> <span>{t('vw.ab.hinterlegt')}</span></label>{/if}
                <button class="btn" class:primary={art === 'feststellung' || !!a.festgestellt_am} disabled={busy || (art === 'offenlegung' && !a.festgestellt_am)}>{t('vw.ab.erfassen')}</button>
              </form>
            {/if}
          </li>
        </ul>
      {/each}
      <section class="note attn" role="note">
        <p class="strong">{t('vw.ab.og')}</p>
        <p>{a.ordnungsgeld.text}</p>
        <p class="quiet">{t('vw.ab.og.danach', { kleinst: geld(a.ordnungsgeld.herabgesetzt_kleinst_hinterlegt), klein: geld(a.ordnungsgeld.herabgesetzt_klein), uebrige: geld(a.ordnungsgeld.herabgesetzt_uebrige) })}</p>
      </section>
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
        <label class="field"><span>{t('vw.post.steuerart')}</span>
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
  {:else if teil === 'post' && bescheid}
    {@const b = bescheid}
    <h2 class="titel">{st(b.steuerart)} {b.jahr} · {t(`vw.art.${b.art}` as Key)}</h2>
    {#if !b.bestaetigt}<Naechster text={b.naechster_schritt} />{/if}
    {#if b.einspruchsfrist}
      <p>{t('vw.kette', { a: datum(b.einspruchsfrist.aufgabe), b: datum(b.einspruchsfrist.bekanntgabe), c: datum(b.einspruchsfrist.fristende) })}</p>
    {:else if b.frist_bis}
      <p>{t('vw.frist', { tag: datum(b.frist_bis) })}</p>
    {/if}
    <h3>{t('vw.vergleich')}</h3>
    {#if b.abweichungen.length}
      <div class="table">
        <table aria-label={t('vw.vergleich')}>
          <thead><tr><th scope="col"></th><th scope="col" class="num">{t('vw.erklaert')}</th><th scope="col" class="num">{t('vw.bescheid')}</th><th scope="col" class="num">{t('vw.abweichung')}</th></tr></thead>
          <tbody>
            {#each b.abweichungen as z (z.bezeichnung)}
              <tr><td class="first">{z.bezeichnung}</td><td class="num" data-label={t('vw.erklaert')}>{geld(z.erklaert)}</td><td class="num" data-label={t('vw.bescheid')}>{geld(z.bescheid)}</td><td class="num" data-label={t('vw.abweichung')}>{geld(z.abweichung)}</td></tr>
            {/each}
          </tbody>
        </table>
      </div>
    {:else}
      <p class="quiet">{t('vw.keine_abweichung')}</p>
    {/if}
    {#if b.zahlungen.length}
      <ul class="rows">{#each b.zahlungen as z (z.bezeichnung + z.faellig)}<li><span>{z.bezeichnung}</span><span>{geld(z.betrag)}{#if z.faellig}{' · '}{datum(z.faellig)}{/if}</span></li>{/each}</ul>
    {/if}
    <details><summary>{t('vw.wege')}</summary><ul>{#each b.wege as w}<li>{w}</li>{/each}</ul><p class="quiet">{t('vw.wege.fall')}</p></details>
    <p class="actions left">
      {#if !b.bestaetigt}<button class="btn primary" disabled={busy} onclick={() => tun(() => command('bescheid.bestaetigen', { id: b.id }), t('toast.gespeichert'))}>{t('vw.passt')}</button>{/if}
      {#if b.einspruch_id}<span class="quiet">{t('vw.einspruch.da')}</span>{:else}<button class="btn" disabled={busy} onclick={() => tun(() => command('einspruch.vorbereiten', { bescheid_id: b.id }), t('vw.einspruch.da'))}>{t('vw.einspruch')}</button>{/if}
    </p>
  {:else if teil === 'zahlungen'}
    <h2 class="titel">{t('vw.zahlungen.titel')} {jahr}</h2>
    <nav class="tabs" aria-label={t('vw.zahlungen.titel')}>
      {#each ['offen', 'bezahlt', 'alle'] as f}<a href={'#/steuern/verwaltung/zahlungen?f.zustand=' + f} aria-current={filter === f ? 'page' : undefined} onclick={(e) => (e.preventDefault(), setQuery({ 'f.zustand': f }))}>{t(`vw.f.${f}` as Key)}</a>{/each}
    </nav>
    {#if zahlZeilen.length}
      <ul class="rows">
        {#each zahlZeilen as z (z.schluessel)}
          <li data-testid="zahlung-{z.schluessel}">
            <div class="was">
              <span class="strong">{z.bezeichnung}</span>
              <p class="quiet">{z.faellig ? datum(z.faellig) : ''} · {t('vw.zahl.empfaenger')} {z.empfaenger} · <span use:tip={t('vw.zahl.zweck')}>{z.verwendungszweck}</span>{#if z.solidaritaetszuschlag} · {t('vw.zahl.soli', { b: geld(z.solidaritaetszuschlag) })}{/if}</p>
            </div>
            <div class="tun">
              <span class="amount">{z.betrag ? geld(z.betrag) : t('vw.zahl.ohne_betrag')}</span>
              {#if z.zustand === 'bezahlt'}<span class="quiet">{t('vw.zahl.bezahlt_am', { tag: datum(z.gezahlt_am) })}{#if z.bankumsatz_id} · {t('vw.zahl.bank')}{:else if z.buchung_id} · {t('vw.zahl.gebucht')}{/if}</span>
                {#if z.kandidat}<button type="button" class="btn primary" disabled={busy} use:tip={t('vw.zahl.abgleichen.tip')} onclick={() => abgleichen(z.schluessel, z.kandidat!, false)}>{t('vw.zahl.abgleichen')}</button>{/if}
              {:else if z.betrag}
                {#if offenFuer === z.schluessel}
                  <form class="inline-form" onsubmit={(e) => (e.preventDefault(), z.kandidat ? abgleichen(z.schluessel, z.kandidat, true) : vermerken(z.schluessel))}>
                    <label class="field"><span>{t('vw.zahl.am')}</span><input type="date" bind:value={bezahlt[z.schluessel]} required /></label>
                    {#if !z.kandidat && konten.length > 1}<label class="field"><span>{t('vw.zahl.konto')}</span><select bind:value={konto}>{#each konten as k (k.bankkonto_id)}<option value={k.bankkonto_id}>{k.name}</option>{/each}</select></label>{/if}
                    <button class="btn primary" disabled={busy}>{z.kandidat ? t('vw.zahl.abgleichen') : t('aktion.speichern')}</button>
                  </form>
                {:else if z.kandidat}<button type="button" class="btn primary" use:tip={t('vw.zahl.abgleichen.tip')} onclick={() => ((offenFuer = z.schluessel), (bezahlt[z.schluessel] = heute()))}>{t('vw.zahl.abgleichen')}</button>
                {:else}<button type="button" class="btn" onclick={() => ((offenFuer = z.schluessel), (bezahlt[z.schluessel] = heute()))}>{t('vw.zahl.bezahlt')}</button>{/if}
              {/if}
            </div>
          </li>
        {/each}
      </ul>
    {:else}
      <p class="quiet">{t('vw.zahl.leer')}</p>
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
        <form class="inline-form" onsubmit={(e) => (e.preventDefault(), tun(() => command('dauerfristverlaengerung.extern_erfassen', { jahr: dfvJahr, uebermittelt_am: externAm, transferticket: ticket, ...(externKz38.trim() ? { kz38: externKz38.trim().replace(/\./g, '') } : {}) }), t('toast.gespeichert')).then(() => (externAuf = false)))}>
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
  .kal .aus .strong {
    color: var(--ink-2);
  }
</style>
