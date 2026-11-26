<script lang="ts">
  // The payroll calendar of a year (payroll.calendar): ELStAM per month, Beitragsnachweis and due
  // day per Einzugsstelle, Lohnsteuer-Anmeldung with its payment, the SV reports; the same entries
  // fristen.liste shows.
  import { query, type QueryResult } from '../../lib/api'
  import { t, datum } from '../../lib/i18n.svelte'
  import type { Key } from '../../lib/strings'
  import Refusal from '../../lib/Refusal.svelte'
  import { zeitraumName } from '../../lib/lohn'

  let { jahr }: { jahr: number } = $props()
  let k = $state<QueryResult<'payroll.calendar'> | null>(null)
  let error = $state<unknown>(null)
  $effect(() => {
    const j = jahr
    query('payroll.calendar', { jahr: j }).then(
      (r) => (k = r),
      (e) => (error = e),
    )
  })
  const klasse = (l: string) => (l === 'erledigt' ? 'an' : l === 'abgelaufen' || l === 'heute' ? 'attn' : '')
</script>

<section class="block" data-testid="lohnkalender">
  <h2 class="list-head">{t('lohn.k.titel', { jahr })}</h2>
  <p class="small quiet">{t('lohn.k.zeile')}</p>
  <Refusal {error} />
  {#if k?.fristen.length}
    <ul class="rows">
      {#each k.fristen as f (f.meldungsart + f.zeitraum.kennung + f.abgabe_bis)}
        <li>
          <span class="mono">{datum(f.abgabe_bis)}</span>
          <span>{f.meldungsart === 'lohnsteuer_anmeldung' ? t('lohn.lsta.titel', { zeitraum: zeitraumName(f.zeitraum.kennung) }) : f.zeitraum.kennung}{#if f.zahlung_bis && f.zahlung_bis !== f.abgabe_bis}<br /><span class="small quiet">{t('lohn.k.zahlung', { datum: datum(f.zahlung_bis) })}</span>{/if}</span>
          <span class="status {klasse(f.lage)}">{t(`lohn.k.lage.${f.lage}` as Key)}</span>
        </li>
      {/each}
    </ul>
  {:else if k}
    <p class="small quiet">{t('lohn.k.leer')}</p>
  {/if}
</section>

<style>
  .block {
    margin-top: var(--s6);
  }
  .rows {
    list-style: none;
    padding: 0;
  }
  .rows li {
    display: grid;
    grid-template-columns: 11ch minmax(0, 1fr) auto;
    gap: var(--s2) var(--s3);
    align-items: baseline;
    padding: var(--s2) 0;
    border-bottom: var(--hairline);
  }
</style>
