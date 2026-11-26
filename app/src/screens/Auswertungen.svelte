<script lang="ts">
  import Glosse from '../lib/Glosse.svelte'
  // Auswertungen: the reports of Reports 1 (Übersicht, BWA, SuSa, Offene Posten, GuV, Bilanz,
  // Liquidität, Kostenstellen; Bericht.svelte, Uebersicht.svelte) under one period kept in the URL,
  // with the drill-down behind every figure (Drill.svelte), then Kontenplan and Journal. The tabs
  // GuV and Bilanz exist only for a Mandant that keeps a balance sheet; the Journal belongs to the
  // Profi-Ansicht (its tab shows while the switch is on or its route is open). Journal: the shared table, a Buchung with
  // more than two lines folds, a Storno is a Buchung of its own linked to its original, footer with
  // Soll, Haben and Saldo over everything the filters show. Kontenplan: grouped by Kontenklasse,
  // collapsible, with the balance per class; a Konto opens its account sheet.
  import { reiter } from '../lib/reiter'
  import { untrack } from 'svelte'
  import { query, type Schemas } from '../lib/api'
  import { app } from '../lib/app.svelte'
  import { t, datum } from '../lib/i18n.svelte'
  import { seg, route, href, go } from '../lib/router.svelte'
  import { geld, zurueck } from '../lib/buch'
  import Table, { type Col } from '../lib/Table.svelte'
  import Refusal from '../lib/Refusal.svelte'
  import Buchung from './Buchung.svelte'
  import Kontoblatt from './Kontoblatt.svelte'
  import Manuell from './Manuell.svelte'
  import OffenePosten from './OffenePosten.svelte'
  import Bericht from './Bericht.svelte'
  import Uebersicht from './Uebersicht.svelte'
  import Drill from './Drill.svelte'
  import Kostenstellen from './Kostenstellen.svelte'
  import Anlagen from './Anlagen.svelte'
  import { PRESETS, preset, spanne, periode, gemerkt, wjLaden, type Preset } from '../lib/zeitraum.svelte'
  import { heute } from '../lib/mandant'
  import { tip } from '../lib/tip'
  import type { Key } from '../lib/strings'

  type Bu = Schemas['Buchung']
  type Kp = Schemas['Kontenplan']
  const s = $derived(seg())
  const BERICHTE = ['uebersicht', 'bwa', 'susa', 'guv', 'bilanz', 'liquiditaet', 'kostenstellen'] as const
  type BerichtTab = (typeof BERICHTE)[number]
  const tab = $derived(s[1] ?? 'uebersicht')
  const bericht = $derived((BERICHTE as readonly string[]).includes(tab) ? (tab as BerichtTab) : null)
  const TABS = $derived(
    ['uebersicht', 'bwa', 'susa', 'offene-posten', ...(app.info?.bilanz === false ? [] : app.info?.bilanzbericht === false ? ['guv'] : ['guv', 'bilanz']), 'liquiditaet', 'kostenstellen', 'kontenplan', ...(app.info?.bilanz === false ? [] : ['anlagen']), ...(app.profi || tab === 'journal' ? ['journal'] : [])],
  )
  // The period: in the URL of the reports, remembered for a tab that has none.
  wjLaden()
  const zr = $derived(periode())
  const tabHref = (x: string) => href(`/auswertungen/${x}`, (BERICHTE as readonly string[]).includes(x) ? (Object.keys(zr).length ? zr : gemerkt()) : {})
  let kopf = $state<{ von: string; bis: string; vergleich: { von: string; bis: string } | null } | null>(null)
  function waehlen(p: Preset, monat?: string) {
    const z = spanne(p, monat)
    const oa = route.query.oa || undefined
    go(`/auswertungen/${tab}`, p === 'vz' ? { oa } : { zr: p, von: z.von, bis: z.bis, oa })
  }
  /** The months that can be chosen: the last 24 up to this one. */
  const MONATE = (() => {
    const [y, m] = heute().split('-').map(Number)
    return Array.from({ length: 24 }, (_, i) => {
      const d = new Date(Date.UTC(y, m - 1 - i, 1))
      return d.toISOString().slice(0, 7)
    })
  })()
  const monatName = (ym: string) => new Intl.DateTimeFormat(document.documentElement.lang === 'en' ? 'en-GB' : 'de-DE', { month: 'long', year: 'numeric' }).format(new Date(ym + '-15'))

  // Konten for the filter of the Journal and the labels of the Kontenplan.
  let plan = $state<Kp | null>(null)
  let error = $state<unknown>(null)
  query('chart_of_accounts.get', {}).then((p) => (plan = p), (e) => (error = e))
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
    {#if bericht && bericht !== 'uebersicht' && bericht !== 'liquiditaet'}<a class="btn" href="#/konto/unternehmen/daten">{t('au.datev')}</a>{/if}
  </div>
  <nav class="tabs" use:reiter aria-label={t('nav.auswertungen')}>
    {#each TABS as x (x)}<a href={tabHref(x)} aria-current={tab === x ? 'page' : undefined}>{t(`tab.${x}` as Key)}</a>{/each}
  </nav>
  <Refusal {error} />

  {#if bericht}
    <div class="zeit">
      <label class="field inline">
        <span class="sr">{t('au.zr')}</span>
        <select value={preset()} onchange={(e) => waehlen(e.currentTarget.value as Preset)}>
          {#each PRESETS as p (p)}<option value={p}>{t(`au.zr.${p}` as Key)}</option>{/each}
        </select>
      </label>
      {#if preset() === 'monat'}
        <label class="field inline"><span class="sr">{t('au.zr.monat.l')}</span><select value={route.query.von?.slice(0, 7)} onchange={(e) => waehlen('monat', e.currentTarget.value)}>{#each MONATE as m (m)}<option value={m}>{monatName(m)}</option>{/each}</select></label>
      {:else if preset() === 'eigen'}
        <label class="field inline"><span class="sr">{t('tabelle.von')}</span><input type="date" value={route.query.von ?? ''} onchange={(e) => go(`/auswertungen/${tab}`, { ...route.query, zr: 'eigen', von: e.currentTarget.value })} /></label>
        <label class="field inline"><span class="sr">{t('tabelle.bis')}</span><input type="date" value={route.query.bis ?? ''} onchange={(e) => go(`/auswertungen/${tab}`, { ...route.query, zr: 'eigen', bis: e.currentTarget.value })} /></label>
      {/if}
      {#if bericht !== 'liquiditaet' && bericht !== 'kostenstellen'}
        <label class="switch abschluss" use:tip={t('au.ab.tip')}>
          <input type="checkbox" role="switch" checked={!route.query.oa} onchange={(e) => go(`/auswertungen/${tab}`, { ...route.query, oa: e.currentTarget.checked ? undefined : '1' })} data-testid="mit-abschluss" />
          <span>{t('au.ab')}</span>
        </label>
      {/if}
      {#if kopf && bericht !== 'liquiditaet'}
        <span class="quiet small" data-testid="zeitraum">{bericht === 'bilanz' ? t('au.stichtag', { date: datum(kopf.bis) }) : `${datum(kopf.von)} – ${datum(kopf.bis)}`}{#if kopf.vergleich}{' · '}{t('au.vgl', { name: bericht === 'bilanz' ? datum(kopf.vergleich.bis) : `${datum(kopf.vergleich.von)} – ${datum(kopf.vergleich.bis)}` })}{/if}</span>
      {/if}
    </div>
    {#if bericht === 'uebersicht'}
      <Uebersicht bind:kopf />
    {:else}
      {#key bericht}<Bericht tab={bericht} bind:kopf />{/key}
      {#if bericht === 'kostenstellen'}<Kostenstellen />{/if}
    {/if}
    <p class="quiet small fuss">{t('aus.foot')}</p>
  {:else if tab === 'journal'}
    <p class="actions left"><button type="button" class="btn" aria-pressed={alle} onclick={() => (alle = !alle)}>{t(alle ? 'journal.alle_zu' : 'journal.alle_auf')}</button></p>
    <Table label={t('auswertungen.journal')} columns={cols} liste="journal.list" csv="journal.csv" {reload}>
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
        {:else}<Glosse text={c.value(b)} />{/if}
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
  {:else if tab === 'anlagen'}
    <Anlagen />
  {:else if tab === 'kontenplan' && plan}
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

<style>
  .zeit {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--s2) var(--s3);
    margin-bottom: var(--s4);
  }
  .fuss {
    margin-top: var(--s5);
  }
  @media (max-width: 760px) {
    .zeit .field {
      flex: 1 1 100%;
    }
  }
</style>

{#if bericht && s.length > 2}
  {#key s.slice(2).join('/')}<Drill base={`/auswertungen/${bericht}`} titel={t(`tab.${bericht}` as Key)} chain={s.slice(2)} />{/key}
{:else if tab === 'journal' && s[2] === 'neu'}
  <Manuell close={schliessen} />
{:else if tab === 'journal' && s[2]}
  {#key s[2]}<Buchung buchungId={s[2]} close={schliessen} trail={[[t('auswertungen.journal'), schliessen]]} />{/key}
{:else if tab === 'kontenplan' && s[2]}
  {#key s[2]}<Kontoblatt konto={s[2]} close={schliessen} />{/key}
{/if}
