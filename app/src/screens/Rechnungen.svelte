<script lang="ts">
  import Glosse from '../lib/Glosse.svelte'
  import { untrack } from 'svelte'
  // Einnahmen > Rechnungen: every Rechnung with its state, the sums of what is open and overdue.
  // Below the list: "neu" (the editor), "hochladen" (an own Rechnung), "angaben" (Rechnungsangaben)
  // and one Rechnung by its id.
  import { t, datum } from '../lib/i18n.svelte'
  import { geld } from '../lib/buch'
  import { ZUSTAENDE, punkt, type Rechnungszeile } from '../lib/einnahmen.svelte'
  import type { Key } from '../lib/strings'
  import Table, { type Col } from '../lib/Table.svelte'
  import { liste as alle } from '../lib/liste'
  import RechnungEditor from './RechnungEditor.svelte'
  import Rechnung from './Rechnung.svelte'
  import RechnungHochladen from './RechnungHochladen.svelte'
  import Rechnungsangaben from './Rechnungsangaben.svelte'

  let { id }: { id?: string } = $props()
  const basis = '#/einnahmen/rechnungen'
  const trail = $derived<[string, string][]>([[t('nav.einnahmen'), '#/einnahmen'], [t('ein.tab.rechnungen'), basis]])
  let kunden = $state<{ geschaeftspartner_id: string; name: string }[]>([])
  alle<{ geschaeftspartner_id: string; name: string }>('geschaeftspartner.liste', { filter: { rolle: ['kunde'] }, sort: 'name', seite: 1, pro: 500 }).then((r) => (kunden = r.rows), () => {})
  const cols = $derived<Col<Rechnungszeile>[]>([
    { key: 'nummer', label: t('re.nummer'), sort: true, value: (r) => r.nummer ?? t('re.ohne_nummer') },
    { key: 'kunde', label: t('re.kunde'), main: false, value: (r) => r.kunde + (r.art !== 'rechnung' ? ` · ${t(`re.art.${r.art}` as Key)}` : '') },
    { key: 'rechnungsdatum', label: t('re.datum'), sort: true, date: true, value: (r) => datum(r.rechnungsdatum) },
    { key: 'faellig_am', label: t('re.faellig'), sort: true, value: (r) => datum(r.faellig_am) },
    { key: 'zustand', label: t('re.stand'), options: ZUSTAENDE.map((z) => [z, t(`re.zustand.${z}` as Key)]), value: (r) => t(`re.zustand.${r.zustand}` as Key) },
    { key: 'kunde_id', label: t('re.kunde'), hidden: true, combo: kunden.length > 12, options: kunden.map((k) => [k.geschaeftspartner_id, k.name] as [string, string]), value: () => '' },
    { key: 'brutto', label: t('re.betrag'), sort: true, value: (r) => geld(r.brutto) },
  ])
  let reload = $state(0)
  $effect(() => {
    if (!id) untrack(() => reload++)
  })
</script>

<Table label={t('ein.tab.rechnungen')} columns={cols} liste="rechnung.liste" csv="rechnungen.csv" {reload}>
  {#snippet cell(r, c)}
    {#if c.key === 'nummer'}<a href={`${basis}/${r.rechnung_id}`}><strong>{c.value(r)}</strong></a>
    {:else if c.key === 'brutto'}<span class="betrag">{c.value(r)}</span>
    {:else if c.key === 'zustand'}<span class="status {punkt(r.zustand)}"><Glosse text={c.value(r)} /></span>
    {:else}<Glosse text={c.value(r)} />{/if}
  {/snippet}
  {#snippet foot(p)}
    {@const s = p.roh as { summe_offen: string; summe_ueberfaellig: string }}
    <tr class="summe"><td colspan="5">{t('re.summe.offen')}</td><td class="betrag" data-testid="summe-offen">{geld(s.summe_offen)}</td></tr>
    <tr class="summe"><td colspan="5">{t('re.summe.ueberfaellig')}</td><td class="betrag">{geld(s.summe_ueberfaellig)}</td></tr>
  {/snippet}
</Table>
<p class="quiet small unter">{t('ra.zeile')} <a href={`${basis}/angaben`}>{t('ra.titel')}</a></p>

{#if id === 'neu'}
  <RechnungEditor close={basis} {trail} />
{:else if id === 'hochladen'}
  <RechnungHochladen close={basis} {trail} />
{:else if id === 'angaben'}
  <Rechnungsangaben close={basis} {trail} />
{:else if id}
  {#key id}<Rechnung {id} close={basis} {trail} />{/key}
{/if}
