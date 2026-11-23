<script lang="ts">
  // Warnings of a successful Command, shown as they arrive. They never block.
  import type { Warnung } from './api'
  let { warnungen }: { warnungen?: Warnung[] | null } = $props()
</script>

{#if warnungen?.length}
  <ul class="warnungen" role="status">
    {#each warnungen as w (w.code)}<li data-code={w.code}>{w.text}</li>{/each}
  </ul>
{/if}
