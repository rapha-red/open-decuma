<script lang="ts">
  // The step-up of ADR 0036: a critical Command (Freigabe, password, API-Schlüssel, deletion)
  // answered second_factor_required. The second factor is set up here, at this moment; the
  // Command is then repeated where the person was (lib/api.ts).
  import { onZweiterFaktor } from './api'
  import { app } from './app.svelte'
  import { t } from './i18n.svelte'
  import Sicherheit from '../screens/Sicherheit.svelte'

  let dialog = $state<HTMLDialogElement>()
  let fertig = $state<((ok: boolean) => void) | null>(null)
  onZweiterFaktor.fn = () =>
    new Promise<boolean>((ok) => {
      fertig = ok
      queueMicrotask(() => dialog?.showModal())
    })
  function ende(ok: boolean) {
    if (ok && app.account) app.account.zweiter_faktor_aktiv = true
    dialog?.close()
    fertig?.(ok)
    fertig = null
  }
</script>

<!-- Leaving the place (another screen) ends the step-up: the Command waits for nothing any more. -->
<svelte:window onhashchange={() => fertig && ende(false)} />

<dialog class="sheet" bind:this={dialog} aria-labelledby="stepup-title" oncancel={(e) => (e.preventDefault(), ende(false))}>
  {#if fertig}
    <div class="sheet-body">
      <h2 id="stepup-title" tabindex="-1">{t('stepup.titel')}</h2>
      <p class="quiet">{t('stepup.text')}</p>
      <Sicherheit einrichtung={() => ende(true)} />
      <p><button type="button" class="btn" onclick={() => ende(false)}>{t('aktion.abbrechen')}</button></p>
    </div>
  {/if}
</dialog>
