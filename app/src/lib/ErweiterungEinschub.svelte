<script lang="ts">
  // A place inside an open screen where an extension may add a block (`Erweiterung.einschub`),
  // e.g. what a step costs in a hosted build. `frei` stays true unless the extension holds the
  // step back (it calls `frei(false)` until it is done). Without an extension: nothing, frei.
  import { aufruf } from './api'
  import { app, erweiterung, inhaber } from './app.svelte'
  import { lang } from './i18n.svelte'
  import { go, route } from './router.svelte'

  let { ort, daten, frei = $bindable(true) }: { ort: string; daten: Record<string, unknown>; frei?: boolean } = $props()
  let el = $state<HTMLElement>()

  $effect(() => {
    const m = erweiterung.modul
    if (!el || !m?.einschub) return
    return (
      m.einschub(el, {
        ort,
        daten,
        frei: (ok: boolean) => (frei = ok),
        pfad: route.path,
        query: { ...route.query },
        lang: lang(),
        angemeldet: true,
        mandant: app.mandant,
        inhaber: inhaber(),
        call: aufruf,
        go,
      }) || undefined
    )
  })
</script>

<div class="erweiterung-einschub" bind:this={el}></div>
