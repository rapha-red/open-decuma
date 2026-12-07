<script lang="ts">
  // The step-up of ADR 0036: a critical Command (Freigabe, password, API-Schlüssel, deletion,
  // Bankzugang, rights) answered second_factor_required. Without the second factor it is set up
  // here, at this moment; with it on, the person confirms a current code (the session's last one
  // is older than the instance allows). The Command is then repeated where the person was (lib/api.ts).
  import { command, onZweiterFaktor } from './api'
  import { app } from './app.svelte'
  import { t } from './i18n.svelte'
  import Refusal from './Refusal.svelte'
  import CodeFeld from './CodeFeld.svelte'
  import Sicherheit from '../screens/Sicherheit.svelte'

  let code = $state('')
  let wiederherstellung = $state(false)
  let fehler = $state<unknown>(null)
  let busy = $state(false)
  async function bestaetigen(e: SubmitEvent) {
    e.preventDefault()
    busy = true
    try {
      await command('session.confirm_second_factor', { code: code.trim() })
      ende(true)
    } catch (err) {
      fehler = err
    } finally {
      busy = false
    }
  }

  let dialog = $state<HTMLDialogElement>()
  let fertig = $state<((ok: boolean) => void) | null>(null)
  // Fixed when the sheet opens: switching the factor on in the sheet keeps its set-up steps.
  let mitCode = $state(false)
  onZweiterFaktor.fn = () =>
    new Promise<boolean>((ok) => {
      mitCode = !!app.account?.zweiter_faktor_aktiv
      fertig = ok
      queueMicrotask(() => dialog?.showModal())
    })
  function ende(ok: boolean) {
    if (ok && app.account) app.account.zweiter_faktor_aktiv = true
    code = ''
    wiederherstellung = false
    fehler = null
    dialog?.close()
    fertig?.(ok)
    fertig = null
  }
</script>

<!-- Leaving the place (another screen) ends the step-up: the Command waits for nothing any more. -->
<svelte:window onhashchange={() => fertig && ende(false)} />

<dialog class="sheet" bind:this={dialog} aria-labelledby="stepup-title" oncancel={(e) => (e.preventDefault(), ende(false))}>
  {#if fertig && mitCode}
    <div class="sheet-body">
      <h2 id="stepup-title" tabindex="-1">{t('stepup.code.titel')}</h2>
      <p class="quiet">{t('stepup.code.text')}</p>
      <form onsubmit={bestaetigen} novalidate>
        <Refusal error={fehler} id="stepup-error" />
        {#if wiederherstellung}
          <div class="field">
            <label for="stepup-code">{t('code.wiederherstellung')}</label>
            <input id="stepup-code" autocomplete="off" autocapitalize="none" spellcheck="false" bind:value={code} required aria-invalid={!!fehler || undefined} aria-describedby={fehler ? 'stepup-error' : undefined} />
          </div>
        {:else}
          <div class="field">
            <label for="stepup-code-0" id="stepup-code-label">{t('code.label')}</label>
            <CodeFeld id="stepup-code" bind:value={code} invalid={!!fehler} describedby={fehler ? 'stepup-error' : undefined} />
          </div>
        {/if}
        <button class="btn primary wide" disabled={busy}>{t('code.aktion')}</button>
      </form>
      <p><button type="button" class="link-btn" onclick={() => ((wiederherstellung = !wiederherstellung), (code = ''))}>{t(wiederherstellung ? 'code.zurueck_zum_code' : 'code.statt')}</button></p>
      <p><button type="button" class="btn" onclick={() => ende(false)}>{t('aktion.abbrechen')}</button></p>
    </div>
  {:else if fertig}
    <div class="sheet-body">
      <h2 id="stepup-title" tabindex="-1">{t('stepup.titel')}</h2>
      <p class="quiet">{t('stepup.text')}</p>
      <Sicherheit einrichtung={() => ende(true)} />
      <p><button type="button" class="btn" onclick={() => ende(false)}>{t('aktion.abbrechen')}</button></p>
    </div>
  {/if}
</dialog>
