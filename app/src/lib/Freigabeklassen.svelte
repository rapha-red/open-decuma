<script lang="ts" module>
  import type { Schemas } from './api'
  type Klasse = Schemas['Freigabeklasse']
  // Every Freigabeklasse of the instance in its order (the generated type is the server's enum:
  // a class added there fails the check here until it has its place).
  const REIHE: Record<Klasse, true> = { ledger_write: true, filing: true, money: true, external_communication: true, bulk_correction: true, submission: true, administration: true }
  export const KLASSEN = Object.keys(REIHE) as Klasse[]
</script>

<script lang="ts">
  // The one list of Freigabeklassen to grant, for an API-Schlüssel and for an app connected over
  // OAuth: same labels, same order. `angeboten` limits it (what an app asked for); a class in
  // `nie` stays visible, unchecked and disabled, with the reason.
  import { t } from './i18n.svelte'
  import type { Key } from './strings'
  import { tip } from './tip'

  let { gewaehlt = $bindable([]), angeboten = KLASSEN, nie = {} }: { gewaehlt?: Klasse[]; angeboten?: Klasse[]; nie?: Partial<Record<Klasse, string>> } = $props()
</script>

{#each KLASSEN.filter((k) => angeboten.includes(k) || nie[k]) as k (k)}
  {#if nie[k]}
    <label class="check"><input type="checkbox" disabled /><span><span use:tip={t(`klasse.${k}.tip` as Key)}>{t(`klasse.${k}` as Key)}</span><br /><span class="quiet small" data-testid="klasse-nie">{nie[k]}</span></span></label>
  {:else}
    <label class="check"><input type="checkbox" value={k} bind:group={gewaehlt} /><span use:tip={t(`klasse.${k}.tip` as Key)}>{t(`klasse.${k}` as Key)}</span></label>
  {/if}
{/each}
