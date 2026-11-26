<script lang="ts">
  import Glosse from '../lib/Glosse.svelte'
  // Ausgaben > Eingangsrechnungen: every incoming invoice with Lieferant, date, the check of the
  // invoice requirements, whether it is paid and the amount (eingangsrechnung.liste). A row opens
  // its Vorgang as a sheet below the list. A Verbindlichkeit booked without Belegdaten is a row
  // too, marked, so the open rest of the list is the figure "Noch zu bezahlen" of the Übersicht.
  import { untrack } from 'svelte'
  import { t, datum } from '../lib/i18n.svelte'
  import { seg, route, href } from '../lib/router.svelte'
  import { geld, zurueck } from '../lib/buch'
  import type { Schemas } from '../lib/api'
  import type { Key } from '../lib/strings'
  import Table, { type Col } from '../lib/Table.svelte'
  import Vorgang from './Vorgang.svelte'

  type Z = Schemas['Eingangsrechnungszeile']
  const s = $derived(seg())
  const ZAHLUNG = ['offen', 'teilweise', 'bezahlt', 'ohne_posten']
  const PRUEFUNG = ['ok', 'fehlgeschlagen', 'nicht_geprueft']
  const cols: Col<Z>[] = [
    { key: 'lieferant', label: t('er.lieferant'), value: (z) => z.lieferant ?? z.buchungstext ?? t('er.ohne_lieferant') },
    { key: 'rechnungsnummer', label: t('er.nummer'), value: (z) => z.rechnungsnummer ?? '' },
    { key: 'belegdatum', label: t('er.datum'), sort: true, date: true, value: (z) => datum(z.belegdatum) },
    { key: 'pruefung', label: t('er.pruefung'), tip: t('er.pruefung.tip'), options: PRUEFUNG.map((x) => [x, t(`er.pruefung.${x}` as Key)]), value: (z) => t(`er.pruefung.${z.pruefung}` as Key) },
    { key: 'zahlung', label: t('er.zahlung'), options: ZAHLUNG.map((x) => [x, t(`er.zahlung.${x}` as Key)]), value: (z) => t(`er.zahlung.${z.zahlung}` as Key) },
    { key: 'brutto', label: t('er.betrag'), sort: true, num: true, value: (z) => geld(z.brutto, z.waehrung) },
  ]
  let reload = $state(0)
  $effect(() => {
    if (!s[2]) untrack(() => reload++)
  })
  const offen = (id: string) => href(`/ausgaben/eingangsrechnungen/${id}`, route.query)
  const schliessen = $derived(zurueck('/ausgaben/eingangsrechnungen'))
</script>

<Table label={t('er.tab')} columns={cols} liste="eingangsrechnung.liste" csv="eingangsrechnungen.csv" {reload}>
  {#snippet cell(z, c)}
    {#if c.key === 'lieferant'}{#if z.vorgang_id}<a href={offen(z.vorgang_id)}>{c.value(z)}</a>{:else}{c.value(z)}{/if}{#if z.rueckfrage_offen || z.wartet_auf_berichtigung}<br /><span class="status attn small"><Glosse text={z.wartet_auf_berichtigung ? t('er.wartet') : t('zustand.rueckfrage')} /></span>{/if}
      {#if z.ohne_belegdaten}<br /><span class="status attn small" data-testid="er-ohne-belegdaten">{t('er.ohne_belegdaten')}</span>{#if z.vorgang_id}{' '}<a class="small" href={offen(z.vorgang_id)}>{t('er.belegdaten_ergaenzen')}</a>{/if}{/if}
    {:else if c.key === 'brutto'}<span class="betrag">{c.value(z)}</span>
    {:else if c.key === 'zahlung'}<span class="status" class:an={z.zahlung === 'bezahlt'} class:attn={z.zahlung === 'offen'} data-testid="er-zahlung"><Glosse text={c.value(z)} /></span>
    {:else if c.key === 'pruefung'}<span class="status" class:attn={z.pruefung === 'fehlgeschlagen'}><Glosse text={c.value(z)} /></span>
    {:else}<Glosse text={c.value(z)} />{/if}
  {/snippet}
</Table>
<p class="quiet small">{t('er.kommen')} <a href="#/eingang">{t('nav.eingang')}</a></p>

{#if s[2]}
  {#key s[2]}<Vorgang vorgangId={s[2]} close={schliessen} trail={[[t('nav.ausgaben'), '#/ausgaben'], [t('er.tab'), schliessen]]} />{/key}
{/if}
