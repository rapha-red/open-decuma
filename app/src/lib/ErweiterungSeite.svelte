<script lang="ts">
  // A page of an extension (`installation.links.erweiterung`): the module renders into this element
  // and is called again when the route, the language or the Mandant changes.
  import { aufruf } from './api'
  import { app, erweiterung, inhaber } from './app.svelte'
  import { lang } from './i18n.svelte'
  import { go, route } from './router.svelte'

  let { angemeldet = true }: { angemeldet?: boolean } = $props()
  let el = $state<HTMLElement>()

  $effect(() => {
    const m = erweiterung.modul
    if (!el || !m) return
    return m.zeigen(el, {
      pfad: route.path,
      query: { ...route.query },
      lang: lang(),
      angemeldet,
      mandant: app.mandant,
      inhaber: inhaber(),
      call: aufruf,
      go,
    }) || undefined
  })
</script>

<div class="erweiterung" bind:this={el}></div>
