<script lang="ts" module>
  // Kept in memory only, between the password step and the code step, and for the address on
  // "Schau in dein Postfach". Never in the URL.
  const merk = { email: '', passwort: '' }
</script>

<script lang="ts">
  // The six screens of sign-in and registration, in one bare layout without the shell.
  import { onMount } from 'svelte'
  import { command, query, Problem } from '../lib/api'
  import { app, laden } from '../lib/app.svelte'
  import { t, lang, setLang } from '../lib/i18n.svelte'
  import { route, go, seg } from '../lib/router.svelte'
  import Passwort from '../lib/Passwort.svelte'
  import Refusal from '../lib/Refusal.svelte'
  import Sicherheit from './Sicherheit.svelte'
  import Icon from '../lib/Icon.svelte'
  import { PUBLIC } from '../lib/routes'
  import { toast } from '../lib/toast.svelte'

  const s = seg()
  const schritt = s.join('/')
  let email = $state(merk.email)
  let passwort = $state('')
  let code = $state('')
  let wiederherstellung = $state(false)
  let agb = $state(false)
  let error = $state<unknown>(null)
  let busy = $state(false)
  let fertig = $state(false)
  let heading = $state<HTMLElement>()
  let form = $state<HTMLFormElement>()
  /** The state of the Einrichtungscode in the link: offen, abgelaufen, benutzt, unbekannt. */
  let codeStand = $state('')
  // Self-hosted without SMTP or with closed registration (ADR 0036).
  const zu = $derived(app.links.registrierung === 'geschlossen')
  const oeffentliche = $derived(app.seiten.filter((p) => p.ort === 'oeffentlich'))
  // The hosted edition (DECUMA_EDITION=gehostet): hosted texts, never a command for a server.
  const gehostet = $derived(app.links.gehostet === true)
  const ohneMail = $derived(app.links.zustellung === 'protokoll')
  const dev = $derived(app.links.zustellung === 'dev_post')
  const LINK_BEFEHL = 'docker compose exec decuma decuma einrichtungslink'
  const resetBefehl = $derived(`docker compose exec decuma decuma zugang-zuruecksetzen ${/^\S+@\S+\.\S+$/.test(email.trim()) ? email.trim() : t('sh.fp.platz')}`)
  const kopieren = async (text: string) => {
    await navigator.clipboard?.writeText(text)
    toast(t('toast.kopiert'))
  }

  onMount(() => {
    heading?.focus()
    if (gehostet && schritt === 'einrichtung') go('/anmelden')
    if (schritt === 'anmelden/code' && !merk.passwort) go('/anmelden')
    if (schritt === 'registrieren/bestaetigen' && route.query.token) bestaetigen(route.query.token)
    if (schritt === 'einrichtung')
      route.query.code
        ? query('installation.einrichtungscode_lesen', { code: route.query.code }).then((r) => (codeStand = r.zustand), (e) => ((codeStand = 'unbekannt'), (error = e)))
        : (codeStand = 'ohne')
  })

  async function run(fn: () => Promise<unknown>) {
    busy = true
    error = null
    try {
      await fn()
    } catch (e) {
      error = e
      // The error is announced; the focus goes to the first field concerned.
      queueMicrotask(() => form?.querySelector<HTMLElement>('input')?.focus())
    } finally {
      busy = false
    }
  }

  // The instance sets the session cookie (HttpOnly); the app never holds the token.
  async function angemeldet() {
    merk.passwort = ''
    await laden()
    // Only an app route counts as the way back, never a sign-in screen.
    const z = route.query.zurueck
    const ziel = z && !PUBLIC.includes(z.split(/[/?]/).filter(Boolean)[0]) ? z : undefined
    go(app.mandanten.length ? (ziel ?? '/startseite') : '/start')
  }

  const anmelden = (e: SubmitEvent) => {
    e.preventDefault()
    return run(async () => {
      try {
        await command('sitzung.anmelden', { email, passwort })
        await angemeldet()
      } catch (p) {
        // `validation` on sign-in means the second factor is on and the code is missing: the code
        // step follows, with the password kept in memory.
        if (p instanceof Problem && p.code === 'validation') {
          merk.email = email
          merk.passwort = passwort
          return go('/anmelden/code', { zurueck: route.query.zurueck })
        }
        throw p
      }
    })
  }

  const mitCode = (e: SubmitEvent) => {
    e.preventDefault()
    return run(async () => {
      await command('sitzung.anmelden', { email: merk.email, passwort: merk.passwort, code })
      await angemeldet()
    })
  }

  const registrieren = (e: SubmitEvent) => {
    e.preventDefault()
    return run(async () => {
      await command('account.registrieren', { email, passwort })
      merk.email = email
      // Without SMTP the operator's open registration counts the address as confirmed: straight in.
      if (ohneMail) {
        await command('sitzung.anmelden', { email, passwort })
        return angemeldet()
      }
      go('/registrieren/bestaetigen')
    })
  }

  // The first Account through the Einrichtungslink: confirmed by the link, then the second factor.
  const einrichten = (e: SubmitEvent) => {
    e.preventDefault()
    return run(async () => {
      await command('account.registrieren', { email, passwort, einrichtungscode: route.query.code })
      await command('sitzung.anmelden', { email, passwort })
      merk.passwort = passwort
      app.links.eingerichtet = true
      go('/einrichtung/zweiter-faktor')
    })
  }

  async function faktorFertig() {
    merk.passwort = ''
    await laden()
    go(app.mandanten.length ? '/startseite' : '/start')
  }

  // Without SMTP: a recovery code instead of the mailed link.
  const mitWiederherstellung = (e: SubmitEvent) => {
    e.preventDefault()
    return run(async () => {
      await command('account.passwort_mit_wiederherstellungscode', { email, code, neues_passwort: passwort })
      fertig = true
    })
  }

  const erneut = () => run(async () => {
    await command('account.email_bestaetigung_anfordern', { email: merk.email || email })
    fertig = true
  })

  function bestaetigen(token: string) {
    return run(async () => {
      await command('account.email_bestaetigen', { token })
      // Signed in already (same browser): on to the onboarding; otherwise sign in first.
      try {
        await laden()
        go(app.mandanten.length ? '/startseite' : '/start')
      } catch {
        go('/anmelden', { zurueck: '/start', bestaetigt: '1' })
      }
    })
  }

  const vergessen = (e: SubmitEvent) => {
    e.preventDefault()
    return run(async () => {
      await command('account.passwort_vergessen', { email })
      fertig = true
    })
  }

  const neu = (e: SubmitEvent) => {
    e.preventDefault()
    return run(async () => {
      await command('account.passwort_zuruecksetzen', { token: route.query.token ?? '', neues_passwort: passwort })
      fertig = true
    })
  }

  const links = $derived([app.links.agb ? 'agb' : '', app.links.datenschutz ? 'datenschutz' : ''].filter(Boolean).join('+'))
</script>

<!-- a command for the server: one line to copy -->
{#snippet befehl(cmd: string)}
  {#if !gehostet}<div class="cmd"><code>{cmd}</code><button type="button" class="btn" onclick={() => kopieren(cmd)}><Icon name="kopieren" size={16} /> {t('aktion.kopieren')}</button></div>{/if}
{/snippet}

<!-- `decuma dev` collects the mail instead of sending it -->
{#snippet devPost()}
  {#if dev}<p class="quiet">{t('postfach.dev')} <a href="/dev/post" target="_blank" rel="noopener">{t('postfach.dev.link')}</a></p>{/if}
{/snippet}

<header class="bare-top">
  <a class="wordmark" href="#/anmelden"><img src="/icon.svg" alt="" width="20" height="20" />Decuma</a>
  <div class="bare-end">
    <div class="langs" role="group" aria-label={t('sprache.label')}>
      <button type="button" class="btn" aria-pressed={lang() === 'de'} onclick={() => setLang('de')}>DE</button>
      <button type="button" class="btn" aria-pressed={lang() === 'en'} onclick={() => setLang('en')}>EN</button>
    </div>
    {#if gehostet}<a href="https://decuma.de">{t('website')}</a>{/if}
  </div>
</header>

<main class="narrow" id="main">
  {#if schritt === 'anmelden'}
    <h1 tabindex="-1" bind:this={heading}>{t('anmelden.titel')}</h1>
    <p class="quiet">{t('anmelden.intro')}</p>
    {#if route.query.bestaetigt}<p class="note" role="status">{t('anmelden.bestaetigt')}</p>{/if}
    <form bind:this={form} onsubmit={anmelden} novalidate>
      <Refusal {error} id="auth-error" href={(error as { code?: string } | null)?.code === 'not_authenticated' ? '#/anmelden/passwort' : undefined} />
      <div class="field">
        <label for="email">{t('feld.email')}</label>
        <input id="email" type="email" autocomplete="username" bind:value={email} required aria-invalid={!!error || undefined} aria-describedby={error ? 'auth-error' : undefined} />
      </div>
      <Passwort id="passwort" label={t('feld.passwort')} bind:value={passwort} autocomplete="current-password" invalid={!!error} describedby={error ? 'auth-error' : undefined}>
        {#snippet kopf()}<a href="#/anmelden/passwort">{t('anmelden.vergessen')}</a>{/snippet}
      </Passwort>
      <button class="btn primary wide" disabled={busy}>{t('anmelden.aktion')}</button>
    </form>
    {#if !gehostet && app.links.eingerichtet === false}
      <h2 class="label">{t('sh.set.ohne.title')}</h2>
      <p class="quiet">{t('sh.set.ohne.line')}</p>
      {@render befehl(LINK_BEFEHL)}
    {:else if zu}
      <p class="quiet">{t(gehostet ? 'hg.in.zu' : 'sh.in.zu')}</p>
    {:else}
      <p>{t('anmelden.neu')} <a href="#/registrieren">{t('anmelden.registrieren')}</a></p>
    {/if}
  {:else if schritt === 'einrichtung'}
    {#if codeStand === 'offen'}
      <h1 tabindex="-1" bind:this={heading}>{t('sh.set.title')}</h1>
      <p class="quiet">{t('sh.set.line')}</p>
      <form bind:this={form} onsubmit={einrichten} novalidate>
        <Refusal {error} id="auth-error" />
        <div class="field">
          <label for="email">{t('feld.email')}</label>
          <input id="email" type="email" autocomplete="username" bind:value={email} required aria-invalid={!!error || undefined} aria-describedby={error ? 'auth-error' : undefined} />
        </div>
        <Passwort id="passwort" label={t('feld.passwort')} bind:value={passwort} autocomplete="new-password" regel invalid={!!error} describedby={error ? 'auth-error' : undefined} />
        <button class="btn primary wide" disabled={busy}>{t('sh.set.go')}</button>
      </form>
      <p class="quiet">{t('sh.set.gilt')}</p>
    {:else if codeStand}
      {@const art = codeStand === 'benutzt' ? 'benutzt' : codeStand === 'ohne' ? 'ohne' : 'abgelaufen'}
      <h1 tabindex="-1" bind:this={heading}>{t(`sh.set.${art}.title`)}</h1>
      <Refusal {error} />
      <p>{t(art === 'ohne' ? 'sh.set.ohne.line' : `sh.set.${art}.line`)}</p>
      {#if art === 'benutzt'}<a class="btn primary wide" href="#/anmelden">{t('anmelden.aktion')}</a>{/if}
      {#if art !== 'ohne'}<p class="quiet">{t(`sh.set.${art}.next`)}</p>{/if}
      {@render befehl(LINK_BEFEHL)}
    {/if}
  {:else if schritt === 'einrichtung/zweiter-faktor'}
    <h1 tabindex="-1" bind:this={heading}>{t('sh.set2.title')}</h1>
    <p class="quiet">{t('sh.set2.line')}</p>
    <Sicherheit einrichtung={faktorFertig} passwort={merk.passwort} />
    <p><button type="button" class="link-btn" onclick={faktorFertig}>{t('sh.zf.spaeter')}</button></p>
    <p class="quiet">{t('sh.zf.spaeter.line')}</p>
  {:else if schritt === 'anmelden/code'}
    <h1 tabindex="-1" bind:this={heading}>{t('code.titel')}</h1>
    <p class="quiet">{t(wiederherstellung ? 'code.intro.wiederherstellung' : 'code.intro')}</p>
    <form bind:this={form} onsubmit={mitCode} novalidate>
      <Refusal {error} id="auth-error" />
      <div class="field row">
        <label for="code">{t(wiederherstellung ? 'code.wiederherstellung' : 'code.label')}</label>
        <input id="code" autocomplete="one-time-code" inputmode={wiederherstellung ? 'text' : 'numeric'} bind:value={code} required aria-invalid={!!error || undefined} aria-describedby={error ? 'auth-error' : undefined} />
      </div>
      <button class="btn primary wide" disabled={busy}>{t('code.aktion')}</button>
    </form>
    <p><button type="button" class="link-btn" onclick={() => ((wiederherstellung = !wiederherstellung), (code = ''))}>{t(wiederherstellung ? 'code.zurueck_zum_code' : 'code.statt')}</button></p>
    <p><a href="#/anmelden">{t('code.zurueck')}</a></p>
  {:else if schritt === 'anmelden/passwort' && ohneMail}
    <!-- no address is looked up before this text, so it cannot say whether an Account exists -->
    <h1 tabindex="-1" bind:this={heading}>{t(fertig ? 'neu.fertig' : 'vergessen.titel')}</h1>
    {#if fertig}
      <p role="status">{t('neu.fertig.text')}</p>
      <a class="btn primary wide" href="#/anmelden">{t('anmelden.aktion')}</a>
    {:else}
      <p>{t('sh.fp.line')}</p>
      <h2 class="label">{t('sh.fp.code')}</h2>
      <p class="quiet">{t('sh.fp.code.line')}</p>
      <form bind:this={form} onsubmit={mitWiederherstellung} novalidate>
        <Refusal {error} id="auth-error" />
        <div class="field">
          <label for="email">{t('feld.email')}</label>
          <input id="email" type="email" autocomplete="username" bind:value={email} required aria-invalid={!!error || undefined} />
        </div>
        <div class="field">
          <label for="code">{t('code.wiederherstellung')}</label>
          <input id="code" autocomplete="off" autocapitalize="none" spellcheck="false" bind:value={code} required aria-invalid={!!error || undefined} />
        </div>
        <Passwort id="passwort" label={t('feld.neues_passwort')} bind:value={passwort} autocomplete="new-password" regel invalid={!!error} />
        <button class="btn primary wide" disabled={busy}>{t('neu.aktion')}</button>
      </form>
      <h2 class="label">{t('sh.fp.server')}</h2>
      <p class="quiet">{t('sh.fp.server.line')}</p>
      {@render befehl(resetBefehl)}
    {/if}
    <p><a href="#/anmelden">{t('code.zurueck')}</a></p>
  {:else if schritt === 'anmelden/passwort'}
    <h1 tabindex="-1" bind:this={heading}>{t('vergessen.titel')}</h1>
    {#if fertig}
      <p role="status">{t('vergessen.unterwegs', { email })}</p>
      {@render devPost()}
      <p><button type="button" class="link-btn" onclick={() => (fertig = false)}>{t('vergessen.andere')}</button></p>
    {:else}
      <form bind:this={form} onsubmit={vergessen} novalidate>
        <Refusal {error} id="auth-error" />
        <div class="field">
          <label for="email">{t('feld.email')}</label>
          <input id="email" type="email" autocomplete="username" bind:value={email} required aria-invalid={!!error || undefined} />
        </div>
        <button class="btn primary wide" disabled={busy}>{t('vergessen.aktion')}</button>
      </form>
    {/if}
    <p><a href="#/anmelden">{t('code.zurueck')}</a></p>
  {:else if schritt === 'anmelden/passwort/neu'}
    <h1 tabindex="-1" bind:this={heading}>{t(fertig ? 'neu.fertig' : 'neu.titel')}</h1>
    {#if fertig}
      <p role="status">{t('neu.fertig.text')}</p>
      <a class="btn primary wide" href="#/anmelden">{t('anmelden.aktion')}</a>
    {:else}
      <form bind:this={form} onsubmit={neu} novalidate>
        <Refusal {error} id="auth-error" />
        <Passwort id="passwort" label={t('feld.neues_passwort')} bind:value={passwort} autocomplete="new-password" regel invalid={!!error} />
        <button class="btn primary wide" disabled={busy}>{t('neu.aktion')}</button>
      </form>
      {#if error}<p><a href="#/anmelden/passwort">{t('neu.neuer_link')}</a></p>{/if}
    {/if}
  {:else if schritt === 'registrieren' && zu}
    <h1 tabindex="-1" bind:this={heading}>{t('sh.reg.zu.title')}</h1>
    {#if gehostet}
      <p>{t('hg.reg.zu.line')}{#if app.links.impressum}{' '}<a href={app.links.impressum} target="_blank" rel="noopener">{t('hg.kontakt')}</a>{/if}</p>
    {:else}
      <p>{t('sh.reg.zu.line')}</p>
    {/if}
    <p><a href="#/anmelden">{t('code.zurueck')}</a></p>
  {:else if schritt === 'registrieren'}
    <h1 tabindex="-1" bind:this={heading}>{t('registrieren.titel')}</h1>
    <form bind:this={form} onsubmit={registrieren} novalidate>
      <Refusal {error} id="auth-error" />
      <div class="field">
        <label for="email">{t('feld.email')}</label>
        <input id="email" type="email" autocomplete="username" bind:value={email} required aria-invalid={!!error || undefined} aria-describedby={error ? 'auth-error' : undefined} />
      </div>
      <Passwort id="passwort" label={t('feld.passwort')} bind:value={passwort} autocomplete="new-password" regel invalid={!!error} describedby={error ? 'auth-error' : undefined} />
      {#if links}
        <label class="check">
          <input type="checkbox" bind:checked={agb} required />
          <span>
            {#if links === 'agb+datenschutz'}
              {t('registrieren.agb.1')}<a href={app.links.agb} target="_blank" rel="noopener">{t('registrieren.agb.nutzungsbedingungen')}</a>{t('registrieren.agb.2')}<a href={app.links.datenschutz} target="_blank" rel="noopener">{t('registrieren.agb.datenschutz')}</a>{t('registrieren.agb.3')}
            {:else if links === 'agb'}
              {t('registrieren.agb.1')}<a href={app.links.agb} target="_blank" rel="noopener">{t('registrieren.agb.nutzungsbedingungen')}</a>{t('registrieren.agb.ende')}
            {:else}
              {t('registrieren.ds.1')}<a href={app.links.datenschutz} target="_blank" rel="noopener">{t('registrieren.agb.datenschutz')}</a>{t('registrieren.agb.3')}
            {/if}
          </span>
        </label>
      {/if}
      <button class="btn primary wide" disabled={busy || (!!links && !agb)}>{t('registrieren.aktion')}</button>
      {#if links && !agb}<p class="quiet">{t('registrieren.agb.fehlt')}</p>{/if}
    </form>
    <p>{t('registrieren.schon')} <a href="#/anmelden">{t('anmelden.aktion')}</a></p>
  {:else if schritt === 'registrieren/bestaetigen'}
    <h1 tabindex="-1" bind:this={heading}>{t('postfach.titel')}</h1>
    {#if route.query.token}
      <Refusal {error} />
      {#if error}
        <div class="field">
          <label for="email">{t('feld.email')}</label>
          <input id="email" type="email" autocomplete="username" bind:value={email} />
        </div>
        {#if fertig}<p role="status">{t('postfach.gesendet')}</p>{/if}
        <button type="button" class="btn primary wide" disabled={busy} onclick={erneut}>{t('postfach.erneut')}</button>
      {:else}
        <p role="status">{t('postfach.pruefe')}</p>
      {/if}
    {:else}
      <p>{merk.email ? t('postfach.text', { email: merk.email }) : t('postfach.text.ohne')}</p>
      {@render devPost()}
      <Refusal {error} />
      {#if fertig}<p role="status">{t('postfach.gesendet')}</p>{/if}
      {#if merk.email}<button type="button" class="btn wide" disabled={busy} onclick={erneut}>{t('postfach.erneut')}</button>{/if}
      <p><a href="#/registrieren">{t('postfach.andere')}</a></p>
    {/if}
  {/if}
</main>

{#if app.links.impressum || oeffentliche.length}
  <!-- the public pages of an extension (a hosted build's prices) beside the legal notice -->
  <footer class="bare-foot">{#each oeffentliche as p (p.pfad)}<a href={'#/' + p.pfad}>{p.titel[lang()]}</a>{/each}{#if app.links.impressum}<a href={app.links.impressum} target="_blank" rel="noopener">{t('impressum')}</a>{/if}</footer>
{/if}

<style>
  /* a command for the server: the line wraps, the button stays beside or below it */
  .cmd {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: var(--s2, 8px) var(--s3, 12px);
    padding: var(--s2, 8px) var(--s2, 8px) var(--s2, 8px) var(--s3, 12px);
    border: 1px solid var(--line);
    border-radius: var(--r, 8px);
  }
  .cmd code {
    min-width: 0;
    overflow-wrap: anywhere;
  }
</style>
