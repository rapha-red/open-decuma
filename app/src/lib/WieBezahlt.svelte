<script lang="ts">
  // "Wie bezahlt?" (D-231, D-279): "Bar" only when the Mandant has a Kasse; without one a line says
  // to take "Privat ausgelegt" or to add a Kasse.
  import { query } from './api'
  import { t } from './i18n.svelte'
  import { BEZAHLT, type Bezahlt } from './buch'
  import type { Key } from './strings'

  let { value = $bindable(), disabled = false }: { value: Bezahlt; disabled?: boolean } = $props()
  let kasse = $state(false)
  query('cash_box.list', {}).then((k) => (kasse = k.length > 0), () => {})
  const wege = $derived(BEZAHLT.filter((b) => b !== 'bar' || kasse || value === 'bar'))
</script>

<label class="field">
  <span>{t('bezahlt.frage')}</span>
  <select bind:value {disabled}>{#each wege as b (b)}<option value={b}>{t(`bezahlt.${b}` as Key)}</option>{/each}</select>
</label>
<p class="quiet">{t(`bezahlt.${value}.zeile` as Key)}</p>
{#if !kasse}<p class="quiet small">{t('bezahlt.ohne_kasse')}</p>{/if}
