<script lang="ts">
  // A sheet has its own route: it opens when the route names it and closing it returns to the
  // route it hangs below. Native <dialog>: focus trap, Escape and backdrop from the platform.
  import type { Snippet } from 'svelte'
  import { onMount } from 'svelte'
  import { t } from './i18n.svelte'
  import { go } from './router.svelte'
  import Icon from './Icon.svelte'
  import Crumbs from './Crumbs.svelte'

  let {
    title,
    sub,
    close,
    trail,
    children,
    foot,
    wide = false,
  }: { title: string; sub?: string; close: string; trail: [string, string][]; children: Snippet; foot?: Snippet; wide?: boolean } = $props()

  let dialog: HTMLDialogElement
  onMount(() => {
    dialog.showModal()
    dialog.querySelector<HTMLElement>('h2')?.focus()
    return () => dialog.open && dialog.close()
  })
  const leave = () => go(close)
</script>

<dialog
  class="sheet"
  class:wide
  bind:this={dialog}
  aria-labelledby="sheet-title"
  oncancel={(e) => {
    e.preventDefault()
    leave()
  }}
  onclick={(e) => e.target === dialog && leave()}
>
  <div class="sheet-head">
    <Crumbs {trail} current={title} />
    <div class="sheet-title">
      <div>
        <h2 id="sheet-title" tabindex="-1">{title}</h2>
        {#if sub}<p class="quiet">{sub}</p>{/if}
      </div>
      <button type="button" class="icon-btn" aria-label={t('sheet.schliessen')} onclick={leave}><Icon name="close" /></button>
    </div>
  </div>
  <div class="sheet-body">{@render children()}</div>
  {#if foot}<div class="sheet-foot">{@render foot()}</div>{/if}
</dialog>
