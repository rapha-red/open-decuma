<script lang="ts" module>
  // Kept in memory only, between the password step and the code step, and for the address on
  // "Schau in dein Postfach". Never in the URL.
  const merk = { email: '', passwort: '' }
</script>

<script lang="ts">
  // The six screens of sign-in and registration, in one bare layout without the shell.
  import { onMount } from 'svelte'
  import { command, pending, Problem } from '../lib/api'
  import { app, laden } from '../lib/app.svelte'
  import { t, lang, setLang } from '../lib/i18n.svelte'
  import { route, go, seg } from '../lib/router.svelte'
  import Passwort from '../lib/Passwort.svelte'
  import Refusal from '../lib/Refusal.svelte'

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

  onMount(() => {
    heading?.focus()
    if (schritt === 'anmelden/code' && !merk.passwort) go('/anmelden')
    if (schritt === 'registrieren/bestaetigen' && route.query.token) bestaetigen(route.query.token)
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

  async function angemeldet(r: { token?: string }) {
    // TEMPORARY until the instance sets the session cookie: keep the token for this tab.
    if (r.token) sessionStorage.setItem('decuma.tmp', r.token)
    merk.passwort = ''
    await laden()
    const ziel = route.query.zurueck
    go(app.mandanten.length ? (ziel ?? '/startseite') : '/start')
  }

  const anmelden = (e: SubmitEvent) => {
    e.preventDefault()
    return run(async () => {
      try {
        const r = await command('sitzung.anmelden', { email, passwort })
        await angemeldet(r)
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
    return run(async () => angemeldet(await command('sitzung.anmelden', { email: merk.email, passwort: merk.passwort, code })))
  }

  const registrieren = (e: SubmitEvent) => {
    e.preventDefault()
    return run(async () => {
      await command('account.registrieren', { email, passwort })
      merk.email = email
      go('/registrieren/bestaetigen')
    })
  }

  const erneut = () => run(async () => {
    await pending('commands', 'account.email_bestaetigung_anfordern', { email: merk.email || email })
    fertig = true
  })

  function bestaetigen(token: string) {
    return run(async () => {
      await pending('commands', 'account.email_bestaetigen', { token })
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
      await pending('commands', 'account.passwort_vergessen', { email })
      fertig = true
    })
  }

  const neu = (e: SubmitEvent) => {
    e.preventDefault()
    return run(async () => {
      await pending('commands', 'account.passwort_zuruecksetzen', { token: route.query.token ?? '', neues_passwort: passwort })
      fertig = true
    })
  }

  const links = $derived([app.links.agb ? 'agb' : '', app.links.datenschutz ? 'datenschutz' : ''].filter(Boolean).join('+'))
</script>

<header class="bare-top">
  <a class="wordmark" href="#/anmelden"><img src="/icon.svg" alt="" width="20" height="20" />Decuma</a>
  <div class="langs" role="group" aria-label={t('sprache.label')}>
    <button type="button" class="btn" aria-pressed={lang() === 'de'} onclick={() => setLang('de')}>DE</button>
    <button type="button" class="btn" aria-pressed={lang() === 'en'} onclick={() => setLang('en')}>EN</button>
  </div>
</header>

<main class="narrow" id="main">
  {#if schritt === 'anmelden'}
    <h1 tabindex="-1" bind:this={heading}>{t('anmelden.titel')}</h1>
    {#if route.query.bestaetigt}<p class="note" role="status">{t('anmelden.bestaetigt')}</p>{/if}
    <form bind:this={form} onsubmit={anmelden} novalidate>
      <Refusal {error} id="auth-error" />
      <div class="field">
        <label for="email">{t('feld.email')}</label>
        <input id="email" type="email" autocomplete="username" bind:value={email} required aria-invalid={!!error || undefined} aria-describedby={error ? 'auth-error' : undefined} />
      </div>
      <Passwort id="passwort" label={t('feld.passwort')} bind:value={passwort} autocomplete="current-password" invalid={!!error} describedby={error ? 'auth-error' : undefined} />
      <p class="right"><a href="#/anmelden/passwort">{t('anmelden.vergessen')}</a></p>
      <button class="btn primary wide" disabled={busy}>{t('anmelden.aktion')}</button>
    </form>
    <p>{t('anmelden.neu')} <a href="#/registrieren">{t('anmelden.registrieren')}</a></p>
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
  {:else if schritt === 'anmelden/passwort'}
    <h1 tabindex="-1" bind:this={heading}>{t('vergessen.titel')}</h1>
    {#if fertig}
      <p role="status">{t('vergessen.unterwegs', { email })}</p>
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
      <Refusal {error} />
      {#if fertig}<p role="status">{t('postfach.gesendet')}</p>{/if}
      {#if merk.email}<button type="button" class="btn wide" disabled={busy} onclick={erneut}>{t('postfach.erneut')}</button>{/if}
      <p><a href="#/registrieren">{t('postfach.andere')}</a></p>
    {/if}
  {/if}
</main>

{#if app.links.impressum}
  <footer class="bare-foot"><a href={app.links.impressum} target="_blank" rel="noopener">{t('impressum')}</a></footer>
{/if}
