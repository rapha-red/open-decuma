<script lang="ts">
  // #/einladung?token=: the invitation of a team member. "Annehmen" accepts at once when signed in
  // with the invited address; otherwise one step with sign-in, the registration beside it. The
  // screen never says whether an Account exists for the address. The address is fixed: the link
  // reached it.
  import { onMount } from 'svelte'
  import { command, query, Problem, type Schemas } from '../lib/api'
  import { app, laden, abgemeldet, waehlen } from '../lib/app.svelte'
  import { t, datum, lang, setLang } from '../lib/i18n.svelte'
  import { route, go, seg } from '../lib/router.svelte'
  import { toast } from '../lib/toast.svelte'
  import type { Key } from '../lib/strings'
  import Passwort from '../lib/Passwort.svelte'
  import Refusal from '../lib/Refusal.svelte'
  import AgbCheck from '../lib/AgbCheck.svelte'
  import { merk } from './Auth.svelte'

  const schritt = seg()[1] ?? ''
  const token = route.query.token ?? ''
  let info = $state<Schemas['EinladungInfo'] | null>(null)
  let error = $state<unknown>(null)
  let ungueltig = $state(false)
  let andere = $state<string | null>(null)
  let abgelehnt = $state(false)
  let passwort = $state('')
  let anzeigename = $state('')
  let agb = $state(false)
  let code = $state('')
  let mitCode = $state(false)
  let busy = $state(false)
  let heading = $state<HTMLElement>()
  // A Berater confirms the Beruf; the Inhaber's choice is the prefill.
  const BERUFE = ['steuerberater', 'wirtschaftspruefer', 'rechtsanwalt', 'buchhalter'] as const
  let beruf = $state<(typeof BERUFE)[number] | undefined>(undefined)
  const berater = $derived(info?.kind === 'berater')
  const mitBeruf = () => (berater ? { beruf: beruf ?? info?.beruf ?? undefined } : {})

  onMount(() => {
    query('invitation.get', { token }).then(
      (i) => ((info = i), queueMicrotask(() => heading?.focus())),
      () => (ungueltig = true),
    )
  })
  const ev = $derived({ wer: info?.eingeladen_von ?? '', mandant: info?.mandant_anzeigename ?? '', mail: info?.email ?? '', ich: andere ?? '' })
  const rechte = $derived(
    info ? [t('recht.buecher'), ...(['verwalten', 'release', 'lohn'] as const).filter((k) => info!.permissions[k]).map((k) => t(`recht.${k === 'release' ? 'freigabe' : k}` as Key))].join(', ') : '',
  )

  async function run(fn: () => Promise<unknown>) {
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

  /** In the Mandant: load the Account, switch into it, to the Startseite. */
  async function drin(mandantId: string) {
    await laden()
    const m = app.mandanten.find((x) => x.mandant_id === mandantId)
    if (m) waehlen(m)
    toast(t('ei.ok', { mandant: ev.mandant }))
    go('/startseite')
  }

  async function annehmen() {
    try {
      const r = await command('invitation.accept', { token, ...mitBeruf() })
      await drin(r.mandant_id)
    } catch (e) {
      if (e instanceof Problem && e.code === 'not_authenticated') return go('/einladung/anmelden', { token })
      if (e instanceof Problem && e.code === 'not_allowed') {
        andere = (await query('account.get', {}).catch(() => null))?.email ?? ''
        return
      }
      throw e
    }
  }

  async function abmelden() {
    await command('session.sign_out', {}).catch(() => {})
    abgemeldet()
    andere = null
    go('/einladung/anmelden', { token })
  }

  const anmelden = (e: SubmitEvent) => {
    e.preventDefault()
    return run(async () => {
      try {
        await command('session.sign_in', { email: info!.email, password: passwort, ...(mitCode ? { code } : {}) })
      } catch (p) {
        // `validation` on sign-in: the second factor is on and the code is missing.
        if (p instanceof Problem && p.code === 'validation' && !mitCode) return void (mitCode = true)
        throw p
      }
      await annehmen()
    })
  }

  const registrieren = (e: SubmitEvent) => {
    e.preventDefault()
    return run(async () => {
      const r = await command('invitation.register', { token, password: passwort, display_name: anzeigename.trim() || undefined, rechtstexte_angenommen: agb, ...mitBeruf() })
      // Without mail the invitation is accepted at once; otherwise when the address is confirmed,
      // and the screen reads the same whether the address had an Account before.
      if (app.links.dispatch === 'protokoll') {
        await command('session.sign_in', { email: info!.email, password: passwort })
        return drin(r.mandant_id)
      }
      await command('session.sign_in', { email: info!.email, password: passwort }).catch(() => {})
      merk.email = info!.email
      go('/registrieren/bestaetigen')
    })
  }
</script>

{#snippet berufFeld()}
  {#if berater && info}
    <div class="field">
      <label for="ei-beruf"><span>{t('team.beruf')}</span> <span class="quiet small">· {t('beruf.selbst')}</span></label>
      <select id="ei-beruf" value={beruf ?? info.beruf ?? ''} onchange={(e) => (beruf = e.currentTarget.value as (typeof BERUFE)[number])} aria-describedby="ei-beruf-zeile" required>
        <option value="" disabled>{t('beruf.waehlen')}</option>
        {#each BERUFE as b (b)}<option value={b}>{t(`beruf.${b}`)}</option>{/each}
      </select>
      <span class="quiet small" id="ei-beruf-zeile">{t('ei.beruf.zeile')}</span>
    </div>
  {/if}
{/snippet}

<header class="bare-top">
  <a class="wordmark" href="#/anmelden"><img src="/icon.svg" alt="" width="20" height="20" />Decuma</a>
  <div class="langs" role="group" aria-label={t('sprache.label')}>
    <button type="button" class="btn" aria-pressed={lang() === 'de'} onclick={() => setLang('de')}>DE</button>
    <button type="button" class="btn" aria-pressed={lang() === 'en'} onclick={() => setLang('en')}>EN</button>
  </div>
</header>

<main class="narrow" id="main">
  {#if ungueltig}
    <h1>{t('ei.ungueltig.titel')}</h1>
    <p>{t('ei.ungueltig.zeile')}</p>
    <p><a href="#/anmelden">{t('ei.zur_anmeldung')}</a></p>
  {:else if !info}
    <p class="quiet" role="status">{t('ei.laedt')}</p>
  {:else if info.state !== 'offen'}
    <h1 tabindex="-1" bind:this={heading}>{t(`ei.${info.state}.titel` as Key)}</h1>
    <p>{t(`ei.${info.state}.zeile` as Key, ev)}</p>
    {#if info.state === 'angenommen'}<a class="btn primary wide" href="#/anmelden">{t('anmelden.aktion')}</a>
    {:else}<p><a href="#/anmelden">{t('ei.zur_anmeldung')}</a></p>{/if}
  {:else if schritt === 'anmelden'}
    <h1 tabindex="-1" bind:this={heading}>{t('anmelden.titel')}</h1>
    <p class="quiet">{t('ei.in.zeile', ev)}</p>
    <form onsubmit={anmelden} novalidate>
      <Refusal {error} id="auth-error" />
      <div class="field">
        <label for="email">{t('feld.email')}</label>
        <input id="email" type="email" autocomplete="username" value={info.email} readonly aria-describedby="ei-fest" />
        <span class="quiet small" id="ei-fest">{t('ei.mail.fest')}</span>
      </div>
      <Passwort id="passwort" label={t('feld.passwort')} bind:value={passwort} autocomplete="current-password" invalid={!!error} describedby={error ? 'auth-error' : undefined} />
      {#if mitCode}
        <div class="field"><label for="code">{t('code.label')}</label><input id="code" autocomplete="one-time-code" inputmode="numeric" bind:value={code} required /></div>
      {/if}
      {@render berufFeld()}
      <button class="btn primary wide" disabled={busy}>{t('ei.anmelden_annehmen')}</button>
    </form>
    <p>{t('ei.in.neu')} <a href={`#/einladung/registrieren?token=${encodeURIComponent(token)}`}>{t('anmelden.registrieren')}</a></p>
  {:else if schritt === 'registrieren'}
    <h1 tabindex="-1" bind:this={heading}>{t('registrieren.titel')}</h1>
    <p class="quiet">{t('ei.reg.zeile', ev)}</p>
    <form onsubmit={registrieren} novalidate>
      <Refusal {error} id="auth-error" />
      <div class="field"><label for="name">{t('feld.dein_name')}</label><input id="name" autocomplete="name" bind:value={anzeigename} /></div>
      <div class="field">
        <label for="email">{t('feld.email')}</label>
        <input id="email" type="email" autocomplete="username" value={info.email} readonly aria-describedby="ei-fest" />
        <span class="quiet small" id="ei-fest">{t('ei.mail.fest')}</span>
      </div>
      <Passwort id="passwort" label={t('feld.passwort')} bind:value={passwort} autocomplete="new-password" regel invalid={!!error} describedby={error ? 'auth-error' : undefined} />
      {@render berufFeld()}
      <AgbCheck bind:checked={agb} />
      <button class="btn primary wide" disabled={busy || ((!!app.links.agb || !!app.links.datenschutz) && !agb)}>{t('ei.registrieren_annehmen')}</button>
    </form>
    <p>{t('registrieren.schon')} <a href={`#/einladung/anmelden?token=${encodeURIComponent(token)}`}>{t('anmelden.aktion')}</a></p>
  {:else if abgelehnt}
    <h1 tabindex="-1">{t('ei.abgelehnt.titel')}</h1>
    <p role="status">{t('ei.abgelehnt.zeile', ev)}</p>
  {:else if andere !== null}
    <h1 tabindex="-1">{t('ei.andere.titel')}</h1>
    <p>{t('ei.andere.zeile', ev)}</p>
    <button type="button" class="btn primary wide" onclick={abmelden}>{t('ei.andere.aktion')}</button>
    <p class="quiet">{t('ei.andere.sonst', ev)}</p>
  {:else}
    <h1 tabindex="-1" bind:this={heading}>{t('ei.titel', ev)}</h1>
    <p>{t('ei.zeile', ev)}</p>
    <p class="quiet">{t('ei.rechte', { rechte })} {t('ei.aendern', ev)}</p>
    {@render berufFeld()}
    <Refusal {error} />
    <div class="actions left">
      <button type="button" class="btn primary" disabled={busy} onclick={() => run(annehmen)}>{t('ei.ja')}</button>
      <button type="button" class="btn" onclick={() => (abgelehnt = true)}>{t('ei.nein')}</button>
    </div>
    <p class="quiet">{t('ei.fuer', { ...ev, datum: datum(info.expires_at) })}</p>
  {/if}
</main>
