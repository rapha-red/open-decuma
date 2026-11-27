<script lang="ts">
  import Glosse from '../lib/Glosse.svelte'
  // Offene Posten (`#/auswertungen/offene-posten`) as of a day (`?stichtag=`, default today): what
  // customers owe and what is owed, with age class, filters, the sums and the count per age class.
  // Derived from the Journal; nobody creates one here. A Posten opens its detail as a sheet.
  import { untrack } from 'svelte'
  import { t, datum } from '../lib/i18n.svelte'
  import { seg, route, href, setQuery } from '../lib/router.svelte'
  import { geld, zurueck } from '../lib/buch'
  import { heute } from '../lib/mandant'
  import { ALTERSKLASSEN, type Posten, type Postensummen } from '../lib/bank'
  import type { Key } from '../lib/strings'
  import Table, { type Col } from '../lib/Table.svelte'
  import PostenSheet from './Posten.svelte'

  const s = $derived(seg())
  const stichtag = $derived(route.query.stichtag || heute())
  const cols: Col<Posten>[] = [
    { key: 'text', label: t('op.wer'), main: true, value: (p) => p.text },
    { key: 'rechnungsnummer', label: t('op.beleg'), value: (p) => p.rechnungsnummer ?? '' },
    { key: 'date', label: t('op.datum'), sort: true, value: (p) => datum(p.date) },
    { key: 'kind', label: t('op.richtung'), options: [['forderung', t('op.forderung')], ['anzahlung', t('op.anzahlung')], ['verbindlichkeit', t('op.verbindlichkeit')]], value: (p) => t(p.kind === 'forderung' ? 'op.forderung' : p.kind === 'anzahlung' ? 'op.anzahlung' : 'op.verbindlichkeit') },
    { key: 'altersklasse', label: t('op.alter'), options: ALTERSKLASSEN.map((k) => [k, t(`op.alter.${k}` as Key)]), value: (p) => t(`op.alter.${p.altersklasse}` as Key) },
    { key: 'remainder', label: t('op.rest'), sort: true, num: true, value: (p) => geld(p.kind === 'verbindlichkeit' ? `-${p.remainder}` : p.remainder) },
  ]
  let summen = $state<Postensummen | null>(null)
  let reload = $state(0)
  $effect(() => {
    if (!s[2]) untrack(() => reload++)
  })
  const zeigen = (id: string) => href(`/auswertungen/offene-posten/${id}`, route.query)
  const schliessen = $derived(zurueck('/auswertungen/offene-posten'))
</script>

<label class="field inline stichtag">
  <span>{t('op.stichtag')}</span>
  <input type="date" value={stichtag} onchange={(e) => setQuery({ stichtag: e.currentTarget.value || undefined, seite: undefined })} />
</label>
{#if summen}
  <ul class="plain alter" aria-label={t('op.filter')}>
    {#each summen.altersklassen as k (k.klasse)}
      {@const an = route.query['f.altersklasse'] === k.klasse}
      <li><button type="button" class="chip" aria-pressed={an} onclick={() => setQuery({ 'f.altersklasse': an ? undefined : k.klasse, seite: undefined })}><span class="quiet">{t(`op.alter.${k.klasse}` as Key)}</span> <strong>{k.count}</strong> <span class="betrag">{geld(k.total)}</span></button></li>
    {/each}
  </ul>
{/if}
<Table label={t('auswertungen.offene_posten')} columns={cols} liste="open_item.list" csv="offene-posten.csv" fest={{ state: ['offen', 'guthaben'] }} bis={stichtag} {reload} onpage={(p) => (summen = p.roh as Postensummen)}>
  {#snippet cell(p, c)}
    {#if c.key === 'text'}<a href={zeigen(p.open_item_id)}>{p.text}</a>{#if p.state === 'guthaben'}<br /><span class="quiet small">{t('op.guthaben')}</span>{/if}
    {:else if c.key === 'remainder'}<span class="betrag">{c.value(p)}</span>
    {:else if c.key === 'kind'}<span class="status" class:attn={p.kind === 'verbindlichkeit'} class:an={p.kind !== 'verbindlichkeit'}><Glosse text={c.value(p)} /></span>
    {:else}<Glosse text={c.value(p)} />{/if}
  {/snippet}
  {#snippet foot(p)}
    {@const r = p.roh as Postensummen}
    <tr class="summe"><td colspan="5">{t('op.summe.forderungen', { n: p.gefiltert })}</td><td class="betrag" data-testid="summe-forderungen">{geld(r.summe_forderungen)}</td></tr>
    <tr class="summe"><td colspan="5">{t('op.summe.verbindlichkeiten')}</td><td class="betrag" data-testid="summe-verbindlichkeiten">{geld(r.summe_verbindlichkeiten)}</td></tr>
  {/snippet}
</Table>
<p class="quiet small">{t('op.herkunft')}</p>

{#if s[2]}
  {#key s[2]}<PostenSheet postenId={s[2]} close={schliessen} trail={[[t('auswertungen.offene_posten'), schliessen]]} />{/key}
{/if}

<style>
  .stichtag {
    margin-bottom: var(--s3);
  }
  .stichtag.field {
    display: flex;
    flex-direction: row;
    align-items: center;
    gap: var(--s3);
  }
  .stichtag.field input {
    width: 11rem;
    max-width: 100%;
  }
  .alter {
    display: flex;
    flex-wrap: wrap;
    gap: var(--s2);
    margin: 0 0 var(--s3);
  }
  .alter li {
    min-height: 0;
    padding: 0;
    border: 0;
  }
  .chip {
    margin: 0;
    display: inline-flex;
    gap: var(--s2);
    align-items: baseline;
    padding: var(--s1) var(--s3);
    min-height: 36px;
    align-items: center;
    border: var(--hairline);
    border-radius: 999px;
    background: none;
    font: inherit;
    font-size: var(--fs-sm);
    white-space: nowrap;
    cursor: pointer;
  }
  .chip[aria-pressed='true'] {
    border-color: var(--accent);
    background: var(--chrome);
  }
</style>
