<script lang="ts">
  // The bank picker (#42, ADR 0058/0059), a sheet over the screen it was opened from
  // (`#/konto/automatisierung/schnittstellen/bankkonto/verbinden`, `?renews=<id>` for a new consent of an earlier
  // Bankzugang): search by name, country (Germany preselected), business or personal, the logos the
  // provider gives (copied by this server, initials where there is none). The chosen bank leads to one step with what happens next and the place where an
  // extension of the installation may add a block before the bank (`bank_connection.start`, may hold
  // the step back); then the account holder goes to the bank, which sends them to /bank/callback. A provider's preparing
  // step (`step: prepare`) runs in the same new tab, which goes on to the bank once
  // `bank_connection.preparation` reads ready.
  import { command, query, datei, type Schemas } from '../lib/api'
  import { t, lang } from '../lib/i18n.svelte'
  import { route } from '../lib/router.svelte'
  import { zurueck } from '../lib/buch'
  import Sheet from '../lib/Sheet.svelte'
  import Refusal from '../lib/Refusal.svelte'
  import ErweiterungEinschub from '../lib/ErweiterungEinschub.svelte'

  type Bank = Schemas['BankInfo']
  type Art = 'business' | 'personal'
  // ponytail: a fixed list of the countries of the EEA; the provider answers an empty list for a country
  // its application does not cover. Read it from the provider when one needs it.
  const LAENDER = ['DE', 'AT', 'BE', 'BG', 'CY', 'CZ', 'DK', 'EE', 'ES', 'FI', 'FR', 'GR', 'HR', 'HU', 'IE', 'IS', 'IT', 'LI', 'LT', 'LU', 'LV', 'MT', 'NL', 'NO', 'PL', 'PT', 'RO', 'SE', 'SI', 'SK']
  const namen = $derived(new Intl.DisplayNames([lang()], { type: 'region' }))
  const laender = $derived([LAENDER[0], ...LAENDER.slice(1).sort((a, b) => (namen.of(a) ?? a).localeCompare(namen.of(b) ?? b, lang()))])

  const schliessen = $derived(zurueck('/konto/automatisierung/schnittstellen/bankkonto'))
  const renews = route.query.renews || undefined
  let land = $state('DE')
  let art = $state<Art>('business')
  let suche = $state('')
  let banken = $state<Bank[] | null>(null)
  let gewaehlt = $state<Bank | null>(null)
  let frei = $state(true)
  let busy = $state(false)
  let error = $state<unknown>(null)

  // A renewal goes to the bank of the Bankzugang it renews, with its country and kind of account.
  if (renews)
    query('bank_connection.list', {}).then((l) => {
      const alt = l.find((z) => z.bank_connection_id === renews)
      if (!alt) return
      land = alt.aspsp_country
      art = alt.psu_type === 'personal' ? 'personal' : 'business'
      gewaehlt = { name: alt.aspsp_name, country: alt.aspsp_country, logo: null }
    }, (e) => (error = e))

  // The banks of the country and kind; the provider caches them for the day.
  $effect(() => {
    const [l, a] = [land, art]
    banken = null
    error = null
    query('bank_connection.banks', { country: l, psu_type: a }).then((b) => land === l && art === a && (banken = b), (e) => (error = e))
  })
  const treffer = $derived((banken ?? []).filter((b) => b.name.toLowerCase().includes(suche.trim().toLowerCase())))
  const kuerzel = (name: string) => name.split(/\s+/).slice(0, 2).map((w) => w[0]).join('').toUpperCase()
  // The logo as this server copies it, fetched once it scrolls into view with the credentials of every
  // call (the instance takes the session cookie only from the app) and shown as a blob: address,
  // released when the picker closes; initials where there is none or it does not load.
  const logos = $state<Record<string, string | null>>({})
  const blobs: string[] = []
  $effect(() => () => blobs.forEach((u) => URL.revokeObjectURL(u)))
  function logoLaden(node: HTMLElement, b: Bank) {
    const key = `${b.country} ${b.name}`
    if (!b.logo || key in logos) return
    const o = new IntersectionObserver(([e]) => {
      if (!e.isIntersecting || key in logos) return
      o.disconnect()
      logos[key] = null
      datei(`/v1/bank_logo?${new URLSearchParams({ country: b.country, name: b.name, psu_type: art })}`).then((blob) => {
        const u = URL.createObjectURL(blob)
        blobs.push(u)
        logos[key] = u
      }, () => {})
    })
    o.observe(node)
    return { destroy: () => o.disconnect() }
  }

  /** The Bankzugang whose bank is open in another tab; this tab waits for it to turn active. */
  let offen = $state<string | null>(null)
  let verbunden = $state(false)
  /** The pending Bankzugang whose preparing step (`step: prepare`) runs in the other tab. */
  let vorbereitung = $state<string | null>(null)
  /** The preparing step is done, but the tab is out of reach: the holder clicks on (a new tab needs a click). */
  let bereit = $state(false)
  /** An installed app's preparing step: a link the holder opens in the browser (never this, the only window). */
  let extern = $state<string | null>(null)
  /** The tab this one opened: navigating a window you opened is allowed across origins. */
  let tab: Window | null = null
  $effect(() => {
    const id = offen
    if (!id) return
    // ponytail: polls every 3 s while the sheet is open; an event stream if many people wait at once.
    const t = setInterval(() => {
      query('bank_connection.list', {}).then((l) => {
        if (offen === id && l.some((z) => z.bank_connection_id === id && z.state === 'active')) verbunden = true
      }, () => {})
    }, 3000)
    return () => clearInterval(t)
  })
  // The preparing step: only `ready` goes on (a closed tab or `unknown` is never "done"); then the
  // start runs again and the same tab goes on to the consent.
  $effect(() => {
    const id = vorbereitung
    if (!id) return
    const t = setInterval(() => {
      if (busy) return
      query('bank_connection.preparation', { id }).then((p) => {
        if (vorbereitung === id && p.state === 'ready' && !busy) fortsetzen()
      }, () => {})
    }, 3000)
    return () => clearInterval(t)
  })

  const starten = () => command('bank_connection.start', { aspsp_name: gewaehlt!.name, aspsp_country: gewaehlt!.country, psu_type: art, renews })

  /** Sends the tab (or, without one, this window) to the answer of a start and waits for its step. */
  function hin(r: Awaited<ReturnType<typeof starten>>) {
    // Only over https (or this instance itself: the fake of `decuma dev` answers its own callback).
    const u = new URL(r.url)
    if (u.protocol !== 'https:' && u.origin !== location.origin) throw new Error('the bank address is not https')
    const prepare = r.step === 'prepare'
    if (!tab && prepare) {
      // An installed app keeps its one window: a provider page without a way back would strand it.
      extern = r.url
      vorbereitung = r.bank_connection_id
      return
    }
    extern = null
    if (!tab) {
      location.href = r.url
      return
    }
    tab.location.href = r.url
    vorbereitung = prepare ? r.bank_connection_id : null
    offen = prepare ? null : r.bank_connection_id
  }

  async function weiter() {
    if (!gewaehlt) return
    busy = true
    error = null
    bereit = false
    // The bank in a new tab (owner 2026-12-07): a provider page that does not send the holder back
    // leaves Decuma open here. Opened at the click (a tab opened after the answer is blocked), sent
    // to the bank once the start answers. An installed app keeps its one window: its new tab is
    // another browser, without the session.
    tab = matchMedia('(display-mode: standalone)').matches ? null : window.open('', '_blank')
    if (tab) tab.opener = null
    try {
      hin(await starten())
    } catch (e) {
      tab?.close()
      error = e
    }
    busy = false
  }

  /** The preparing step is done: start again and send the same tab on to the consent. */
  async function fortsetzen() {
    if (!tab || tab.closed) {
      // Closed by the holder, or cut off by the provider's page: no tab to send on.
      vorbereitung = null
      bereit = true
      return
    }
    busy = true
    try {
      hin(await starten())
    } catch (e) {
      vorbereitung = null
      error = e
    }
    busy = false
  }
</script>

{#snippet logo(b: Bank)}
  {@const src = logos[`${b.country} ${b.name}`]}
  <span class="logo" aria-hidden="true" use:logoLaden={b}>
    {#if src}<img {src} alt="" onerror={() => (logos[`${b.country} ${b.name}`] = null)} />{:else}{kuerzel(b.name)}{/if}
  </span>
{/snippet}

<Sheet title={t(renews ? 'bzg.w.renew' : 'bzg.w.titel')} sub={t('bzg.w.zeile')} close={schliessen} trail={[[t('bank.titel'), schliessen]]}>
  {#if gewaehlt}
    <div class="kopf">{@render logo(gewaehlt)}<strong>{gewaehlt.name}</strong></div>
    {#if verbunden}
      <p role="status">{t('bzg.w.tab.ok', { bank: gewaehlt.name })} <a href="#/konto/automatisierung/schnittstellen/bankkonto">{t('bzg.w.tab.konten')}</a></p>
    {:else if offen}
      <p role="status">{t('bzg.w.tab', { bank: gewaehlt.name })}</p>
    {:else if vorbereitung && extern}
      <p role="status">{t('bzg.w.prep.app', { bank: gewaehlt.name })} <a href={extern} target="_blank" rel="noopener noreferrer">{t('bzg.w.prep.oeffnen')}</a></p>
    {:else if vorbereitung}
      <p role="status">{t('bzg.w.prep', { bank: gewaehlt.name })}</p>
    {:else if bereit}
      <p role="status">{t('bzg.w.prep.ok', { bank: gewaehlt.name })}</p>
    {:else}
      <p>{t('bzg.w.weg', { bank: gewaehlt.name })}</p>
    {/if}
    <ErweiterungEinschub ort="bank_connection.start" daten={{ aspsp_name: gewaehlt.name, aspsp_country: gewaehlt.country, psu_type: art, renews: renews ?? null }} bind:frei />
  {:else}
    <div class="filter">
      <label class="field such"><span>{t('bzg.w.suche')}</span><input type="search" bind:value={suche} placeholder={t('bzg.w.suche.ph')} autocomplete="off" /></label>
      <label class="field"><span>{t('bzg.w.land')}</span><select bind:value={land}>{#each laender as l (l)}<option value={l}>{namen.of(l)}</option>{/each}</select></label>
    </div>
    <div class="actions left" role="group" aria-label={t('bzg.w.art')}>
      {#each ['business', 'personal'] as const as a (a)}<button type="button" class="btn" aria-pressed={art === a} onclick={() => (art = a)}>{t(a === 'business' ? 'bzg.art.business' : 'bzg.art.personal')}</button>{/each}
    </div>
    {#if banken && treffer.length}
      <ul class="banken">
        {#each treffer as b (b.name)}
          <li><button type="button" class="bank" onclick={() => (gewaehlt = b)}>{@render logo(b)}<span>{b.name}</span></button></li>
        {/each}
      </ul>
    {:else if banken}
      <p class="quiet keine">{t('bzg.w.keine')} <a href="#/eingang/import">{t('bzg.datei')}</a></p>
    {/if}
  {/if}
  <Refusal {error} />

  {#snippet foot()}
    {#if gewaehlt}
      {#if !renews}<button type="button" class="btn" onclick={() => (gewaehlt = null)}>{t('aktion.zurueck')}</button>{/if}
      {#if !verbunden}<button type="button" class="btn primary" disabled={busy || !frei} onclick={weiter}>{t(offen || vorbereitung ? 'bzg.w.nochmal' : 'bzg.w.weiter', { bank: gewaehlt.name })}</button>{/if}
    {:else}
      <a class="btn" href={schliessen}>{t('aktion.abbrechen')}</a>
    {/if}
  {/snippet}
</Sheet>

<style>
  .filter {
    display: grid;
    grid-template-columns: minmax(0, 1fr) 12rem;
    gap: var(--s3);
  }
  .banken {
    list-style: none;
    margin: var(--s3) 0 0;
    padding: 0;
    border-top: var(--hairline);
  }
  .bank {
    all: unset;
    box-sizing: border-box;
    width: 100%;
    display: flex;
    align-items: center;
    gap: var(--s3);
    padding: var(--s2) var(--s1);
    border-bottom: var(--hairline);
    cursor: pointer;
  }
  .bank:hover,
  .bank:focus-visible {
    background: var(--chrome);
  }
  .bank:focus-visible {
    outline: 2px solid var(--accent);
  }
  .keine {
    margin: var(--s3) 0 0;
  }
  .kopf {
    display: flex;
    align-items: center;
    gap: var(--s3);
  }
  .logo {
    display: inline-grid;
    place-items: center;
    width: 36px;
    height: 36px;
    flex: none;
    border-radius: var(--r);
    background: var(--chrome);
    font-size: var(--fs-sm);
    font-weight: var(--fw-semibold);
    overflow: hidden;
  }
  .logo img {
    width: 100%;
    height: 100%;
    object-fit: contain;
    background: #fff;
  }
  @media (max-width: 760px) {
    .filter {
      grid-template-columns: 1fr;
    }
  }
</style>
