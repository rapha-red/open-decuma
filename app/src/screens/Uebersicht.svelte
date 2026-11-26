<script lang="ts">
  // Auswertungen > Übersicht: four key figures with the change against the comparison, then the
  // charts, drawn by the app's own code (nothing is loaded at run time). Every figure, bar and
  // segment opens the table behind it. On the phone a chart is a list of rows with the value in
  // the row. No red or green for amounts; every value of a chart also stands as text.
  import { MediaQuery } from 'svelte/reactivity'
  import { query, type Schemas } from '../lib/api'
  import { t, datum } from '../lib/i18n.svelte'
  import { route, href } from '../lib/router.svelte'
  import { geld } from '../lib/buch'
  import { abfrage, monatsEnde } from '../lib/zeitraum.svelte'
  import type { Key } from '../lib/strings'
  import Refusal from '../lib/Refusal.svelte'

  let { kopf = $bindable() }: { kopf?: { von: string; bis: string; vergleich: { von: string; bis: string } | null } | null } = $props()
  let u = $state<Schemas['UebersichtAusgabe'] | null>(null)
  let error = $state<unknown>(null)
  $effect(() => {
    const p = abfrage()
    query('bericht.uebersicht', p).then((x) => ((u = x), (kopf = { ...x.zeitraum, vergleich: x.vergleich ?? null })), (e) => (error = e))
  })
  const phone = new MediaQuery('max-width: 760px')
  const q = $derived(route.query)
  const B = '/auswertungen'
  const n = (v: string | number | null | undefined) => Number(v ?? 0)
  const monatHref = (ym: string, tab = 'guv') => href(`${B}/${tab}`, { zr: 'monat', von: ym + '-01', bis: monatsEnde(ym) })
  const kurzMonat = (ym: string) => new Intl.DateTimeFormat(document.documentElement.lang === 'en' ? 'en-GB' : 'de-DE', { month: 'short' }).format(new Date(ym + '-15'))
  const langMonat = (ym: string) => new Intl.DateTimeFormat(document.documentElement.lang === 'en' ? 'en-GB' : 'de-DE', { month: 'long', year: 'numeric' }).format(new Date(ym + '-15'))

  const zahlen = $derived(
    u
      ? ([
          ['umsatz', u.kennzahlen.umsatz, href(`${B}/guv`, q)],
          ['ergebnis', u.kennzahlen.ergebnis, href(`${B}/guv`, q)],
          ['liq', u.kennzahlen.liquiditaet, href(`${B}/liquiditaet`, q)],
          ['ford', u.kennzahlen.offene_forderungen, href(`${B}/offene-posten`, { stichtag: u.zeitraum.bis, 'f.art': 'forderung' })],
        ] as const)
      : [],
  )
  const delta = (k: Schemas['AuswertungKennzahl']) => (n(k.vergleich) ? `${n(k.veraenderung) >= 0 ? '+' : '−'}${Math.abs(Math.round((n(k.veraenderung) / Math.abs(n(k.vergleich))) * 1000) / 10).toLocaleString(document.documentElement.lang)} %` : `${n(k.veraenderung) > 0 ? '+' : ''}${geld(k.veraenderung)}`)

  const mon = $derived(u?.monate ?? [])
  const maxM = $derived(Math.max(1, ...mon.map((m) => Math.max(n(m.ertrag), -n(m.aufwand)))))
  const maxL = $derived(Math.max(1, ...mon.map((m) => Math.abs(n(m.liquiditaet)))))
  const inZ = (ym: string) => !!u && ym + '-01' >= u.zeitraum.von.slice(0, 8) + '01' && ym <= u.zeitraum.bis.slice(0, 7)
  const aufw = $derived(u?.groesste_aufwendungen ?? [])
  const maxA = $derived(Math.max(1, ...aufw.map((a) => Math.abs(n(a.wert)))))
  type Klasse = { klasse: string; anzahl: number; summe: string }
  const alter = $derived((u?.offene_posten.altersklassen ?? []) as Klasse[])
  const ust = $derived(u?.umsatzsteuer ?? [])
  const maxU = $derived(Math.max(1, ...ust.map((x) => Math.abs(n(x.zahllast)))))
  const w = (v: number, max: number) => `${Math.max(0, Math.min(100, (Math.abs(v) / max) * 100))}%`

  /** The month a pointer or the keyboard is on: its values stand in the line below the chart. */
  let sel = $state<{ c: 'm' | 'l'; i: number } | null>(null)
  const mText = (m: Schemas['AuswertungMonat']) => t('ch.monat.t', { month: langMonat(m.monat), a: geld(m.ertrag), b: geld(String(m.aufwand).replace(/^-/, '')), c: geld(m.ergebnis) })
  const lText = (m: Schemas['AuswertungMonat']) => t('ch.liq.t', { month: langMonat(m.monat), a: geld(m.liquiditaet) })
</script>

<Refusal {error} />
{#if !u && !error}<p class="quiet" role="status">{t('au.laedt')}</p>{/if}
{#if u}
  {#if !mon.some((m) => inZ(m.monat) && (n(m.ertrag) || n(m.aufwand)))}<p class="note hinweise" data-testid="uebersicht-leer">{t('ch.leer.zeitraum')}</p>{/if}
  {#if u.hinweise.length}<p class="note hinweise">{u.hinweise.map((h) => h.text).join(' ')}</p>{/if}
  <div class="keys">
    {#each zahlen as [id, k, ziel] (id)}
      <a class="key" href={ziel} data-testid={'kz-' + id}>
        <span class="label">{t(`ch.${id}` as Key)}</span>
        <span class="wert">{geld(k.wert)}</span>
        <span class="small quiet">{u.vergleich ? t('ch.gegen', { diff: delta(k), name: `${datum(u.vergleich.von)} – ${datum(u.vergleich.bis)}` }) : ''}</span>
      </a>
    {/each}
  </div>

  <div class="charts">
    <figure class="chart wide">
      <figcaption>
        <span class="label">{t('ch.monate')}</span>
        <span class="legend small"><i class="sw e"></i>{t('ch.ertrag')}<i class="sw a"></i>{t('ch.aufwand')}<i class="sw l"></i>{t('ch.erg')}</span>
      </figcaption>
      {#if phone.current}
        <ul class="hrows">
          {#each mon as m (m.monat)}
            <li><a class:in={inZ(m.monat)} href={monatHref(m.monat)}>
              <span class="lab">{kurzMonat(m.monat)}</span>
              <span class="two"><i class="hb e" style:width={w(n(m.ertrag), maxM)}></i><i class="hb a" style:width={w(n(m.aufwand), maxM)}></i></span>
              <span class="num">{geld(m.ergebnis)}</span>
            </a></li>
          {/each}
        </ul>
      {:else}
        <div class="plot" style:--n={mon.length}>
          <svg class="line" viewBox="0 0 {mon.length * 100} 100" preserveAspectRatio="none" aria-hidden="true">
            <polyline points={mon.map((m, i) => `${i * 100 + 50},${100 - (Math.max(0, n(m.ergebnis)) / maxM) * 100}`).join(' ')} />
          </svg>
          {#each mon as m, i (m.monat)}
            <a class="col" class:in={inZ(m.monat)} href={monatHref(m.monat)} onpointerenter={() => (sel = { c: 'm', i })} onfocus={() => (sel = { c: 'm', i })} aria-label={mText(m)}>
              <i class="vb e" style:height={w(n(m.ertrag), maxM)}></i><i class="vb a" style:height={w(n(m.aufwand), maxM)}></i>
            </a>
          {/each}
        </div>
        <div class="axis small" style:--n={mon.length}>{#each mon as m (m.monat)}<span>{kurzMonat(m.monat)}</span>{/each}</div>
        <p class="small read" aria-live="polite">{sel?.c === 'm' && mon[sel.i] ? mText(mon[sel.i]) : t('ch.hinweis')}</p>
      {/if}
    </figure>

    <figure class="chart">
      <figcaption><span class="label">{t('ch.liq.title')}</span></figcaption>
      {#if phone.current}
        <ul class="hrows">
          {#each mon as m (m.monat)}
            <li><a class:in={inZ(m.monat)} href={href(`${B}/liquiditaet`)}><span class="lab">{kurzMonat(m.monat)}</span><span class="two"><i class="hb e" style:width={w(n(m.liquiditaet), maxL)}></i></span><span class="num">{geld(m.liquiditaet)}</span></a></li>
          {/each}
        </ul>
      {:else}
        <div class="plot one" style:--n={mon.length}>
          {#each mon as m, i (m.monat)}
            <a class="col" class:in={inZ(m.monat)} href={href(`${B}/liquiditaet`)} onpointerenter={() => (sel = { c: 'l', i })} onfocus={() => (sel = { c: 'l', i })} aria-label={lText(m)}><i class="vb e" style:height={w(n(m.liquiditaet), maxL)}></i></a>
          {/each}
        </div>
        <div class="axis small" style:--n={mon.length}>{#each mon as m (m.monat)}<span>{kurzMonat(m.monat)}</span>{/each}</div>
        <p class="small read" aria-live="polite">{sel?.c === 'l' && mon[sel.i] ? lText(mon[sel.i]) : mon.length ? lText(mon.at(-1)!) : ''}</p>
      {/if}
    </figure>

    <figure class="chart">
      <figcaption><span class="label">{t('ch.kat')}</span></figcaption>
      <ul class="hrows">
        {#each aufw as a (a.konto)}
          <li><a href={href(`${B}/uebersicht/${a.konto}`, q)}>
            <span class="lab long">{a.kategorie ?? a.bezeichnung}</span><span class="two"><i class="hb e" style:width={w(n(a.wert), maxA)}></i></span><span class="num">{geld(String(a.wert).replace(/^-/, ''))}</span>
          </a></li>
        {:else}<li class="quiet small">{t('ch.leer')}</li>{/each}
      </ul>
    </figure>

    <figure class="chart">
      <figcaption><span class="label">{t('ch.op')} · {datum(u.zeitraum.bis)}</span></figcaption>
      <ul class="hrows">
        {#each alter as a (a.klasse)}
          <li><a href={href(`${B}/offene-posten`, { stichtag: u.zeitraum.bis, 'f.altersklasse': a.klasse })}>
            <span class="lab long">{t(`op.alter.${a.klasse}` as Key)}</span><span class="two"><i class="hb e" style:width={w(n(a.summe), Math.max(1, ...alter.map((x) => n(x.summe))))}></i></span><span class="num">{geld(a.summe)}</span>
          </a></li>
        {/each}
      </ul>
      <p class="small quiet">{t('ch.op.summen', { f: geld(u.offene_posten.summe_forderungen), v: geld(u.offene_posten.summe_verbindlichkeiten) })}</p>
    </figure>

    <figure class="chart">
      <figcaption><span class="label">{t('ch.ust')}</span></figcaption>
      <ul class="hrows">
        {#each ust as x (x.meldung)}
          <li><a href={`#/steuern/${x.meldung}`}>
            <span class="lab long">{x.von.slice(0, 7) === x.bis.slice(0, 7) ? kurzMonat(x.von.slice(0, 7)) : `${datum(x.von)} – ${datum(x.bis)}`}{x.stand_heute ? ` · ${t('ch.ust.heute')}` : ''}</span><span class="two"><i class="hb e" style:width={w(n(x.zahllast), maxU)}></i></span><span class="num">{geld(x.zahllast)}</span>
          </a></li>
        {:else}<li class="quiet small">{t('ch.leer')}</li>{/each}
      </ul>
    </figure>
  </div>
{/if}

<style>
  .hinweise {
    margin-bottom: var(--s4);
  }
  .keys {
    display: grid;
    grid-template-columns: repeat(4, minmax(0, 1fr));
    gap: var(--s4);
    margin-bottom: var(--s6);
  }
  .key {
    display: grid;
    gap: 2px;
    align-content: start;
    min-width: 0;
    padding: var(--s3) 0;
    border-top: 2px solid var(--ink);
    color: inherit;
    text-decoration: none;
  }
  .key:hover {
    border-top-color: var(--accent);
  }
  .key .wert {
    font-size: var(--fs-title);
    font-weight: var(--fw-bold);
    overflow: hidden;
    text-overflow: ellipsis;
  }
  .label {
    color: var(--ink-2);
    font-size: var(--fs-sm);
    font-weight: var(--fw-semibold);
  }
  .charts {
    display: grid;
    grid-template-columns: repeat(2, minmax(0, 1fr));
    gap: var(--s6) var(--s7);
  }
  .chart {
    display: grid;
    gap: var(--s2);
    align-content: start;
    min-width: 0;
    margin: 0;
  }
  .chart.wide {
    grid-column: 1 / -1;
  }
  figcaption {
    display: flex;
    flex-wrap: wrap;
    justify-content: space-between;
    gap: var(--s2) var(--s4);
    padding-bottom: var(--s2);
    border-bottom: var(--hairline);
  }
  .legend {
    display: inline-flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--s2);
  }
  .sw {
    display: inline-block;
    width: 10px;
    height: 10px;
    margin-left: var(--s2);
    border-radius: 2px;
  }
  .e {
    background: var(--series-1);
  }
  .a {
    background: var(--series-2);
  }
  .sw.l {
    width: 14px;
    height: 2px;
    background: var(--ink);
  }
  .plot {
    position: relative;
    display: grid;
    grid-template-columns: repeat(var(--n), minmax(0, 1fr));
    height: 180px;
    border-bottom: 1px solid var(--line);
  }
  .plot.one {
    height: 140px;
  }
  .col {
    display: flex;
    align-items: flex-end;
    justify-content: center;
    gap: 2px;
    padding: 0 12%;
    opacity: 0.6;
  }
  .col.in {
    background: var(--chrome);
  }
  .col.in,
  .col:hover,
  .col:focus-visible {
    opacity: 1;
  }
  .col:hover,
  .col:focus-visible {
    background: var(--chrome);
  }
  .vb {
    flex: 1;
    max-width: 22px;
    min-height: 2px;
    border-radius: 4px 4px 0 0;
  }
  .line {
    position: absolute;
    inset: 0;
    width: 100%;
    height: 100%;
    pointer-events: none;
    z-index: 1;
  }
  .line polyline {
    fill: none;
    stroke: var(--ink);
    stroke-width: 2;
    vector-effect: non-scaling-stroke;
  }
  .axis {
    display: grid;
    grid-template-columns: repeat(var(--n), minmax(0, 1fr));
    text-align: center;
    color: var(--ink-2);
  }
  .read {
    min-height: 1.5em;
  }
  .hrows {
    list-style: none;
    margin: 0;
    padding: 0;
  }
  .hrows li {
    border-bottom: var(--hairline);
  }
  .hrows a {
    display: grid;
    grid-template-columns: 52px minmax(0, 1fr) auto;
    gap: var(--s3);
    align-items: center;
    min-height: 44px;
    color: inherit;
    text-decoration: none;
    font-size: var(--fs-sm);
  }
  .hrows a:has(.long) {
    grid-template-columns: minmax(0, 1.2fr) minmax(0, 1fr) auto;
  }
  .hrows a:hover {
    background: var(--chrome);
  }
  .hrows a.in .lab {
    font-weight: var(--fw-bold);
    color: var(--ink);
  }
  .lab {
    color: var(--ink-2);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .lab.long {
    color: var(--ink);
  }
  .two {
    display: grid;
    gap: 2px;
  }
  .hb {
    display: block;
    height: 8px;
    min-width: 2px;
    border-radius: 0 4px 4px 0;
  }
  .num {
    font-weight: var(--fw-semibold);
    font-variant-numeric: tabular-nums;
    white-space: nowrap;
  }
  @media (max-width: 1100px) {
    .keys {
      grid-template-columns: repeat(2, minmax(0, 1fr));
    }
  }
  @media (max-width: 760px) {
    .charts {
      grid-template-columns: minmax(0, 1fr);
    }
    .key .wert {
      font-size: var(--fs-xl);
    }
  }
</style>
