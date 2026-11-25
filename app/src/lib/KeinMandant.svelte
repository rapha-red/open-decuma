<script lang="ts">
  // The one next step without a Mandant: "Leg dein Unternehmen an", said once per page however many
  // parts of it (the screen, a sheet, each refused query) find no Mandant. Every place renders this
  // mark; the first one in the document shows the step, and the next takes over when it goes.
  import { t } from './i18n.svelte'
  import Naechster from './Naechster.svelte'

  let el = $state<HTMLElement>()
  let erster = $state(false)
  $effect(() => {
    if (!el) return
    const pruefen = () => (erster = document.querySelector('.kein-mandant') === el)
    pruefen()
    const mo = new MutationObserver(pruefen)
    mo.observe(document.body, { childList: true, subtree: true })
    return () => mo.disconnect()
  })
</script>

<div class="kein-mandant" bind:this={el}>{#if erster}<Naechster text={t('start.ohne_mandant')} action={t('mandant.anlegen')} href="#/start" />{/if}</div>
