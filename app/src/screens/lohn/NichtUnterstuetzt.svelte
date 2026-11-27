<script lang="ts">
  // The payroll cases Decuma does not settle (payroll.unsupported_cases), one list with the docs.
  import { query, type QueryResult } from '../../lib/api'
  import { t } from '../../lib/i18n.svelte'

  let u = $state<QueryResult<'payroll.unsupported_cases'> | null>(null)
  query('payroll.unsupported_cases', {}).then(
    (r) => (u = r),
    () => {},
  )
  const faelle = $derived(u?.cases.filter((c) => c.kind === 'case') ?? [])
  const kz = $derived(u?.cases.filter((c) => c.kind === 'kennzahl') ?? [])
</script>

{#if u}
  <details class="block" data-testid="nicht-unterstuetzt">
    <summary>{t('lohn.nu.titel')}</summary>
    <p class="small quiet">{t('lohn.nu.zeile')}</p>
    <ul class="small">{#each faelle as c (c.key)}<li>{c.text}</li>{/each}</ul>
    <p class="small quiet">{t('lohn.nu.kz')}</p>
    <ul class="small">{#each kz as c (c.key)}<li><span class="mono">{c.key}</span> {c.text}</li>{/each}</ul>
  </details>
{/if}

<style>
  .block {
    margin-top: var(--s6);
  }
</style>
