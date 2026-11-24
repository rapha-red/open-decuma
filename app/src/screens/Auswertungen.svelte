<script lang="ts">
  // Auswertungen with the tabs Journal, Kontenplan and Offene Posten (OffenePosten.svelte). Journal: the shared table, a Buchung with
  // more than two lines folds, a Storno is a Buchung of its own linked to its original, footer with
  // Soll, Haben and Saldo over everything the filters show. Kontenplan: grouped by Kontenklasse,
  // collapsible, with the balance per class; a Konto opens its account sheet.
  import { untrack } from 'svelte'
  import { query, type Schemas } from '../lib/api'
  import { app } from '../lib/app.svelte'
  import { t, datum } from '../lib/i18n.svelte'
  import { seg, route, href } from '../lib/router.svelte'
  import { geld, zurueck } from '../lib/buch'
  import Table, { type Col } from '../lib/Table.svelte'
  import Refusal from '../lib/Refusal.svelte'
  import Buchung from './Buchung.svelte'
  import Kontoblatt from './Kontoblatt.svelte'
  import Manuell from './Manuell.svelte'
  import OffenePosten from './OffenePosten.svelte'

  type Bu = Schemas['Buchung']
  type Kp = Schemas['Kontenplan']
  const s = $derived(seg())
  const tab = $derived(s[1] === 'kontenplan' || s[1] === 'offene-posten' ? s[1] : 'journal')

  // Konten for the filter of the Journal and the labels of the Kontenplan.
  let plan = $state<Kp | null>(null)
  let error = $state<unknown>(null)
  query('kontenplan.lesen', {}).then((p) => (plan = p), (e) => (error = e))
  const konten = $derived(plan?.klassen.flatMap((k) => k.konten) ?? [])

  const cols = $derived<Col<Bu>[]>([
    { key: 'nummer', label: t('journal.nr'), sort: true, value: (b) => String(b.nummer) },
    { key: 'datum', label: t('journal.datum'), sort: true, date: true, value: (b) => datum(b.datum) },
    { key: 'text', label: t('journal.text'), main: true, value: (b) => b.text },
    { key: 'konto', label: t('journal.konto'), combo: true, hidden: true, options: konten.map((k) => [k.nummer, `${k.nummer} ${k.bezeichnung}`] as [string, string]), value: () => '' },
    { key: 'art', label: t('journal.art'), hidden: true, options: [['buchung', t('journal.art.buchung')], ['storno', t('journal.art.storno')]], value: (b) => (b.art === 'storno' ? t('journal.art.storno') : '') },
    { key: 'soll', label: t('journal.soll'), num: true, value: (b) => geld(b.soll) },
    { key: 'haben', label: t('journal.haben'), num: true, value: (b) => geld(b.haben) },
  ])
  // Folded: a Buchung with more than two lines shows its lines on request.
  let auf = $state<Record<string, boolean>>({})
  let alle = $state(false)
  const offen = (b: Bu) => alle || auf[b.buchung_id] || b.zeilen.length <= 2
  let reload = $state(0)
  $effect(() => {
    if (!s[2]) untrack(() => reload++)
  })
  const zeigen = (id: string) => href(`/auswertungen/journal/${id}`, route.query)
  const schliessen = $derived(zurueck(`/auswertungen/${tab}`))

  // Kontenplan: classes fold; a click on a Konto opens its sheet.
  let zu = $state<Record<string, boolean>>({})
</script>

<section class="page">
  <div class="page-head">
    <h1>{t('nav.auswertungen')}</h1>
    {#if tab === 'journal' && app.profi}<a class="btn primary" href="#/auswertungen/journal/neu">{t('journal.manuell')}</a>{/if}
  </div>
  <nav class="tabs" aria-label={t('nav.auswertungen')}>
    <a href="#/auswertungen/journal" aria-current={tab === 'journal' ? 'page' : undefined}>{t('auswertungen.journal')}</a>
    <a href="#/auswertungen/kontenplan" aria-current={tab === 'kontenplan' ? 'page' : undefined}>{t('auswertungen.kontenplan')}</a>
    <a href="#/auswertungen/offene-posten" aria-current={tab === 'offene-posten' ? 'page' : undefined}>{t('auswertungen.offene_posten')}</a>
  </nav>
  <Refusal {error} />

  {#if tab === 'journal'}
    <p class="actions left"><button type="button" class="btn" aria-pressed={alle} onclick={() => (alle = !alle)}>{t(alle ? 'journal.alle_zu' : 'journal.alle_auf')}</button></p>
    <Table label={t('auswertungen.journal')} columns={cols} liste="journal.liste" csv="journal.csv" {reload}>
      {#snippet cell(b, c)}
        {#if c.key === 'nummer'}<span class="mono">{b.nummer}</span>
        {:else if c.key === 'text'}
          <a href={zeigen(b.buchung_id)} class:storno={b.art === 'storno'}>{b.art === 'storno' ? `${t('journal.art.storno')}: ` : ''}{b.text}</a>
          {#if b.zeilen.length > 2 && !alle}
            <button type="button" class="link-btn" aria-expanded={offen(b)} onclick={() => (auf[b.buchung_id] = !auf[b.buchung_id])}>{t(offen(b) ? 'journal.zuklappen' : 'journal.aufklappen', { n: b.zeilen.length })}</button>
          {/if}
          {#if offen(b)}
            <ul class="plain buchungszeilen">
              {#each b.zeilen as z (z.pos)}
                <li><span>{app.profi ? `${z.konto} ` : ''}{z.konto_bezeichnung}{app.profi && z.steuerschluessel ? ` · ${z.steuerschluessel}` : ''}</span><span class="betrag">{z.seite === 'soll' ? t('journal.soll') : t('journal.haben')} {geld(z.betrag)}</span></li>
              {/each}
            </ul>
          {/if}
        {:else if c.key === 'soll' || c.key === 'haben'}<span class="betrag">{c.value(b)}</span>
        {:else}{c.value(b)}{/if}
      {/snippet}
      {#snippet foot(p)}
        {@const r = p.roh as { soll: string; haben: string; saldo: string }}
        <tr class="summe">
          <td colspan="3">{t('journal.summe', { n: p.gefiltert })}</td>
          <td class="betrag" data-testid="summe-soll">{geld(r.soll)}</td>
          <td class="betrag" data-testid="summe-haben">{geld(r.haben)}</td>
        </tr>
        <tr class="summe"><td colspan="4">{t('journal.saldo')}</td><td class="betrag" data-testid="summe-saldo">{geld(r.saldo)}</td></tr>
      {/snippet}
    </Table>
  {:else if tab === 'offene-posten'}
    <OffenePosten />
  {:else if plan}
    <p class="quiet">{t('kontenplan.rahmen', { kennung: plan.kontenrahmen.kennung, datum: datum(plan.kontenrahmen.gueltig_ab) })}</p>
    <div class="table">
      <table aria-label={t('auswertungen.kontenplan')}>
        <thead><tr><th scope="col">{t('kontenplan.konto')}</th><th scope="col">{t('kontenplan.bezeichnung')}</th><th scope="col" class="betrag">{t('kontenplan.saldo')}</th></tr></thead>
        {#each plan.klassen as k (k.klasse)}
          <tbody>
            <tr class="gruppe">
              <th scope="rowgroup" colspan="2">
                <button type="button" class="th-btn" aria-expanded={!zu[k.klasse]} onclick={() => (zu[k.klasse] = !zu[k.klasse])}>{k.klasse} {k.bezeichnung} <span class="quiet">{t('kontenplan.anzahl', { n: k.konten.length })}</span></button>
              </th>
              <td class="betrag"><strong>{geld(k.saldo)}</strong></td>
            </tr>
            {#if !zu[k.klasse]}
              {#each k.konten as konto (konto.nummer)}
                <tr>
                  <td class="first mono" data-label={t('kontenplan.konto')}>{konto.nummer}</td>
                  <td data-label={t('kontenplan.bezeichnung')}><a href={href(`/auswertungen/kontenplan/${konto.nummer}`, route.query)}>{konto.bezeichnung}</a></td>
                  <td class="betrag" data-label={t('kontenplan.saldo')}>{geld(konto.saldo)}</td>
                </tr>
              {/each}
            {/if}
          </tbody>
        {/each}
      </table>
    </div>
  {/if}
</section>

{#if tab === 'journal' && s[2] === 'neu'}
  <Manuell close={schliessen} />
{:else if tab === 'journal' && s[2]}
  {#key s[2]}<Buchung buchungId={s[2]} close={schliessen} trail={[[t('auswertungen.journal'), schliessen]]} />{/key}
{:else if tab === 'kontenplan' && s[2]}
  {#key s[2]}<Kontoblatt konto={s[2]} close={schliessen} />{/key}
{/if}
