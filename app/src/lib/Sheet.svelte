<script lang="ts">
  // A sheet has its own route: it opens when the route names it and closing it returns to the
  // route it hangs below. `kopf` stands right of the title (a state and a large amount). Native <dialog>: focus trap, Escape and backdrop from the platform.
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
    kopf,
    wide = false,
  }: { title: string; sub?: string; close: string; trail: [string, string][]; children: Snippet; foot?: Snippet; kopf?: Snippet; wide?: boolean } = $props()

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
    // A file input's closed chooser also fires a bubbling `cancel`: only the dialog's own (Escape) leaves.
    if (e.target !== dialog) return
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
      {#if kopf}<div class="sheet-kopf">{@render kopf()}</div>{/if}
      <button type="button" class="icon-btn" aria-label={t('sheet.schliessen')} onclick={leave}><Icon name="close" /></button>
    </div>
  </div>
  <div class="sheet-body">{@render children()}</div>
  {#if foot}<div class="sheet-foot">{@render foot()}</div>{/if}
</dialog>

<style>
  .sheet-kopf {
    display: flex;
    align-items: center;
    gap: var(--s3);
    margin-left: auto;
    flex-wrap: wrap;
    justify-content: flex-end;
  }
</style>
