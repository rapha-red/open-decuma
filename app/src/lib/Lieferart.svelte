<script lang="ts">
  // Goods or a service, for the row of a period the refusal asks about (a service counts with its last day, goods have
  // a day of their own).
  import { t } from './i18n.svelte'
  import { fragtArt } from './buch'
  import type { Zeile } from './Zeilen.svelte'

  let { zeilen = $bindable(), error }: { zeilen: Zeile[]; error: unknown } = $props()
</script>

{#each zeilen as z, i (i)}
  {#if i === fragtArt(error) || z.istLeistung || z.geliefertAm !== undefined}
    <div class="actions left" style="margin-bottom: var(--s4)" data-testid="supply-kind">
      {#if zeilen.length > 1}<span class="quiet small">{t('art.zeile', { n: i + 1 })}</span>{/if}
      <button type="button" class="btn small" aria-pressed={!!z.istLeistung} onclick={() => ((z.istLeistung = true), (z.geliefertAm = undefined))}>{t('art.dienstleistung')}</button>
      <button type="button" class="btn small" aria-pressed={z.geliefertAm !== undefined} onclick={() => ((z.geliefertAm = ''), (z.istLeistung = undefined))}>{t('art.ware')}</button>
      {#if z.geliefertAm !== undefined}<label class="field"><span>{t('art.ware.tag')}</span><input type="date" bind:value={z.geliefertAm} required /></label>{/if}
    </div>
  {/if}
{/each}
