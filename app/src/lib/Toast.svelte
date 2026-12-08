<script lang="ts">
  import { toastState, dismiss } from './toast.svelte'
  import { t } from './i18n.svelte'
  import { tip } from './tip'

  // An open modal dialog (a sheet, a confirmation) sits in the top layer above the page and makes
  // everything outside it inert. So a toast moves into the topmost open one when it comes: visible
  // above it, its undo usable; and back home when that dialog closes.
  let home: HTMLDivElement
  let region: HTMLDivElement
  $effect.pre(() => {
    void toastState.id
    if (!region) return
    // ponytail: the last modal dialog in document order is taken as the topmost (a confirmation
    // inside a sheet comes after it); track the opening order if two unrelated ones ever stack.
    const host = [...document.querySelectorAll('dialog')].filter((d) => d.matches(':modal')).at(-1) ?? home
    if (region.parentNode === host) return
    host.append(region)
    if (host !== home) host.addEventListener('close', () => home.append(region), { once: true })
  })
</script>

<div class="toast-home" bind:this={home}>
  <div class="toast-region" role="status" aria-live="polite" bind:this={region}>
    {#if toastState.text}
      <div class="toast">
        <span>{toastState.text}</span>
        {#if toastState.undo}
          <button
            type="button"
            class="link-btn"
            use:tip={t('toast.rueckgaengig.tip')}
            onclick={() => {
              toastState.undo?.()
              dismiss()
            }}>{t('toast.rueckgaengig')}</button
          >
        {/if}
      </div>
    {/if}
  </div>
</div>

<style>
  .toast-home {
    display: contents;
  }
</style>
