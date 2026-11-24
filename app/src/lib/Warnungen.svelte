<script lang="ts">
  // Warnings of a successful Command, shown as they arrive. They never block.
  import { ohneBefehle, type Warnung } from './api'
  let { warnungen }: { warnungen?: Warnung[] | null } = $props()
</script>

{#if warnungen?.length}
  <div role="status">
    <ul class="warnungen">
      {#each warnungen as w (w.code)}<li data-code={w.code}>{ohneBefehle(w.text)}</li>{/each}
    </ul>
  </div>
{/if}
