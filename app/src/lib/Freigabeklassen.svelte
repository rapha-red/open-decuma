<script lang="ts" module>
  import type { Schemas } from './api'
  type Klasse = Schemas['Freigabeklasse']
  // Every Freigabeklasse of the instance in its order (the generated type is the server's enum:
  // a class added there fails the check here until it has its place).
  const REIHE: Record<Klasse, true> = { ledger_write: true, administration: true, filing: true, money: true, external_communication: true, bulk_correction: true, submission: true, decision: true }
  export const KLASSEN = Object.keys(REIHE) as Klasse[]
</script>

<script lang="ts">
  // The one list of Freigabeklassen to grant, for an API-Schlüssel and for an app connected over
  // OAuth: same labels, same order, each with what it lets the holder do. `angeboten` limits it (what an app asked for); a class in
  // `nie` stays visible, unchecked and disabled, with the reason.
  import { t } from './i18n.svelte'
  import type { Key } from './strings'

  const id = $props.id()
  let { gewaehlt = $bindable([]), angeboten = KLASSEN, nie = {} }: { gewaehlt?: Klasse[]; angeboten?: Klasse[]; nie?: Partial<Record<Klasse, string>> } = $props()
</script>

{#each KLASSEN.filter((k) => angeboten.includes(k) || nie[k]) as k (k)}
  {#if nie[k]}
    <label class="check"><input type="checkbox" disabled /><span>{t(`klasse.${k}` as Key)}<br /><span class="quiet small" data-testid="klasse-nie">{nie[k]}</span></span></label>
  {:else}
    <label class="check mit"><input type="checkbox" value={k} bind:group={gewaehlt} aria-describedby={`${id}-${k}`} /><span>{t(`klasse.${k}` as Key)}</span></label>
    <p class="quiet small was" id={`${id}-${k}`}>{t(`klasse.${k}.tip` as Key)}</p>
  {/if}
{/each}

<style>
  .mit {
    margin-bottom: 0;
  }
  .was {
    margin: 0 0 var(--s3) calc(16px + var(--s2));
  }
</style>
