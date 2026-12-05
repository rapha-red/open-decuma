<script lang="ts">
  // The consent screen of an app that connects over OAuth (ADR 0046): who asks, where the answer
  // goes, which Mandant and which rights. Connecting is critical like creating an API-Schlüssel:
  // it needs the second factor (set up here if missing, lib/StepUp.svelte).
  import { command, query, type Schemas } from '../lib/api'
  import { app, wechseln } from '../lib/app.svelte'
  import { t } from '../lib/i18n.svelte'
  import { route } from '../lib/router.svelte'
  import Refusal from '../lib/Refusal.svelte'
  import { begriff } from '../lib/begriff'
  import Freigabeklassen from '../lib/Freigabeklassen.svelte'

  const anfrage = { ...route.query } as unknown as Schemas['Anfrage']
  let info = $state<Schemas['AnfrageInfo'] | null>(null)
  let error = $state<unknown>(null)
  let busy = $state(false)
  let mandant = $state(app.mandant?.mandant_id ?? app.mandanten[0]?.mandant_id ?? '')
  let schreiben = $state(false)
  let klassen = $state<Schemas['Freigabeklasse'][]>([])
  // One business or household: no choice to make, and no "Mandant".
  const mehrere = $derived(begriff() === 'mandant' || app.mandanten.length > 1)
  query('oauth.request', anfrage).then((i) => (info = i), (e) => (error = e))

  async function verbinden(e: SubmitEvent) {
    e.preventDefault()
    busy = true
    error = null
    try {
      wechseln(mandant)
      const r = await command('oauth.consent', { anfrage, approval_classes: schreiben ? klassen : [] })
      location.href = r.weiterleitung
    } catch (err) {
      error = err
      busy = false
    }
  }
</script>

<header class="bare-top"><span class="wordmark"><img class="wm" src="/wordmark.svg" alt="Decuma" width="134" height="26" /></span></header>
<main class="narrow" id="main">
  {#if info}
    <h1>{t('verbinden.titel', { app: info.client_name })}</h1>
    <p>{t(mehrere ? 'verbinden.text' : 'verbinden.text.einer', { app: info.client_name })}</p>
    <p class="quiet" id="v-herkunft">{info.client_host ? t('verbinden.herkunft', { host: info.client_host }) : t('verbinden.selbst')}</p>
    <p class="quiet">{t('verbinden.ziel', { host: info.redirect_host })}</p>
    {#if info.nur_lokal}<p class="note attn" role="note">{t('verbinden.lokal')}</p>{/if}
    <form id="verbinden-form" onsubmit={verbinden}>
      {#if mehrere}
        <div class="field">
          <label for="v-mandant">{t('verbinden.mandant')}</label>
          <select id="v-mandant" bind:value={mandant} required>
            {#each app.mandanten as m (m.mandant_id)}<option value={m.mandant_id}>{m.display_name}</option>{/each}
          </select>
        </div>
      {:else}
        <div class="field"><span class="label">{t('verbinden.mandant')}</span><p data-testid="v-mandant">{app.mandanten[0]?.display_name}</p></div>
      {/if}
      <fieldset>
        <legend>{t('verbinden.rechte')}</legend>
        <label class="check"><input type="radio" name="v-art" value={false} bind:group={schreiben} />{t('verbinden.lesen')}</label>
        {#if info.requested.length}
          <label class="check"><input type="radio" name="v-art" value={true} bind:group={schreiben} />{t('verbinden.schreiben')}</label>
          {#if schreiben}
            <Freigabeklassen bind:gewaehlt={klassen} angeboten={info.requested} nie={{ filing: t('klasse.filing.nie_app'), decision: t('klasse.decision.nie_app') }} />
          {/if}
        {/if}
      </fieldset>
      <p class="quiet">{t('verbinden.nie')}</p>
      <Refusal {error} />
      <div class="actions">
        <a class="btn" href={info.ablehnen}>{t('verbinden.ablehnen')}</a>
        <button class="btn primary" disabled={busy || !mandant}>{t('verbinden.erlauben')}</button>
      </div>
    </form>
    <p class="quiet">{t('verbinden.widerruf')}</p>
  {:else if error}
    <h1>{t('verbinden.fehler')}</h1>
    <Refusal {error} />
  {/if}
</main>
