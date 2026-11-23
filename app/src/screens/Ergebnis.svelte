<script lang="ts">
  import type { Karte } from '../lib/belege.svelte'
  let { karte }: { karte: Karte } = $props()
</script>

<article class="karte"><h3>{karte.name}</h3></article>
