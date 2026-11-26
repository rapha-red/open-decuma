<script lang="ts">
  import Glosse from '../lib/Glosse.svelte'
  // One report of the Auswertungen, computed by the instance from the Journal for the URL period:
  // SuSa as a table, GuV, Bilanz, BWA and Kostenstellen as trees, Liquidität eight weeks ahead.
  // Every amount leads on into the drill-down (Drill.svelte); the notes of the report stand as one
  // line above it; the export menu asks the same query for a file.
  import { query, type Schemas } from '../lib/api'
  import { app } from '../lib/app.svelte'
  import { t, datum } from '../lib/i18n.svelte'
  import { route, href } from '../lib/router.svelte'
  import { geld, cent } from '../lib/buch'
  import { speichern } from '../lib/liste'
  import { abfrage, spanne } from '../lib/zeitraum.svelte'
  import Baum, { ids, type Knoten } from '../lib/Baum.svelte'
  import Refusal from '../lib/Refusal.svelte'

  type Tab = 'susa' | 'guv' | 'bilanz' | 'bwa' | 'kostenstellen' | 'liquiditaet'
  let { tab, kopf = $bindable() }: { tab: Tab; kopf?: { von: string; bis: string; vergleich: { von: string; bis: string } | null } | null } = $props()

  type Antwort = { period: { von: string; bis: string }; vergleich?: { von: string; bis: string } | null; notices: Schemas['AuswertungHinweis'][] }
  let r = $state<(Antwort & Record<string, unknown>) | null>(null)
  let error = $state<unknown>(null)
  const NAMEN = { susa: 'report.trial_balance', guv: 'report.profit_and_loss', bilanz: 'report.balance_sheet', bwa: 'report.bwa', kostenstellen: 'report.cost_centers', liquiditaet: 'report.liquidity' } as const
  const name = $derived(NAMEN[tab])
  $effect(() => {
    const p = abfrage()
    r = null
    error = null
    ;(query(name, p) as Promise<Antwort & Record<string, unknown>>).then(
      (x) => ((r = x), (kopf = { ...x.period, vergleich: x.vergleich ?? null })),
      (e) => (error = e),
    )
  })

  const q = $derived(route.query)
  const base = $derived('/auswertungen/' + tab)
  const kontoHref = (k: string) => href(`${base}/${k}`, q)
  /** A period in a column head: numeric, so two of them fit beside the position. */
  const tag = (iso: string) => new Intl.DateTimeFormat(document.documentElement.lang === 'en' ? 'en-GB' : 'de-DE', { day: '2-digit', month: '2-digit', year: '2-digit' }).format(new Date(iso + 'T00:00:00'))
  const kurz = (z: { von: string; bis: string } | null | undefined) => (z ? `${tag(z.von)}–${tag(z.bis)}` : undefined)

  // ---- trees ----
  type K = Schemas['Knoten']
  const baum = (k: K): Knoten => ({ id: k.position, name: `${app.profi ? k.position.replace(/^(guv|aktiva|passiva)\./, '') + ' ' : ''}${k.name}`, wert: k.wert, vergleich: k.vergleich, summe: k.total, kinder: k.kinder.map(baum), konten: k.konten, davon: k.davon })
  const g = $derived(tab === 'guv' && r ? (r as unknown as Schemas['GuvAusgabe']) : null)
  const bil = $derived(tab === 'bilanz' && r ? (r as unknown as Schemas['BilanzAusgabe']) : null)
  const bwa = $derived(tab === 'bwa' && r ? (r as unknown as Schemas['BwaAusgabe']) : null)
  const kst = $derived(tab === 'kostenstellen' && r ? (r as unknown as Schemas['KostenstellenAusgabe']) : null)
  const su = $derived(tab === 'susa' && r ? (r as unknown as Schemas['SusaAusgabe']) : null)
  const lq = $derived(tab === 'liquiditaet' && r ? (r as unknown as Schemas['LiquiditaetAusgabe']) : null)
  const knoten = $derived.by((): Knoten[] => {
    if (g) return [...g.knoten.map(baum), ...(g.nicht_zugeordnet.length ? [{ id: 'nicht_zugeordnet', name: t('au.nicht_zugeordnet'), wert: '', vergleich: '', kinder: [], konten: g.nicht_zugeordnet }] : [])]
    if (bwa) {
      // Short form: a line without a value and without Konten stays out, and a heading with nothing under it.
      type Z = (typeof bwa.rows)[number]
      const posten = (z: Z) => z.kind !== 'summe' && z.kind !== 'ueberschrift'
      const voll = (z: Z) => posten(z) && (n(z.wert) || n(z.vergleich) || z.konten.length)
      const unter = (i: number) => bwa.rows.slice(i + 1).findIndex((x) => !posten(x)) // rows up to the next sum or heading
      const zeilen = bwa.rows.filter((z, i, all) => alle || (z.kind === 'summe' ? true : z.kind === 'ueberschrift' ? all.slice(i + 1, unter(i) < 0 ? undefined : i + 1 + unter(i)).some(voll) : voll(z)))
      return zeilen.map((z) => ({ id: z.zeile, name: z.name, wert: z.kind === 'ueberschrift' ? '' : z.wert, vergleich: z.kind === 'ueberschrift' ? '' : z.vergleich, summe: z.kind === 'summe' || z.kind === 'ueberschrift', kinder: [], konten: z.konten }))
    }
    if (kst) return kst.cost_centers.map((k) => ({ id: 'ks-' + (k.cost_center_id ?? 'ohne'), name: k.cost_center_id ? `${k.number} ${k.name}${k.archived ? ` (${t('kst.archiviert')})` : ''}` : t('kst.ohne'), wert: k.result, vergleich: k.ergebnis_vergleich, kinder: [], konten: k.konten }))
    if (bil) return [...bil.aktiva.map(baum), ...bil.passiva.map(baum)]
    return []
  })
  const n = (v: unknown) => Number(v ?? 0)
  let alle = $state(false)
  let auf = $state<Record<string, boolean>>({})
  const alleIds = $derived(ids(knoten).filter((i) => knoten.length))
  const alleAuf = $derived(alleIds.length > 0 && alleIds.every((i) => auf[i]))
  const setAlle = (v: boolean) => (auf = Object.fromEntries(alleIds.map((i) => [i, v])))
  const cols = $derived<[string, string?]>([kurz(r?.period) ?? '', r?.vergleich ? kurz(r.vergleich) : undefined])
  const bilCols = $derived<[string, string?]>([bil ? datum(bil.stichtag) : '', bil?.vergleich_stichtag ? datum(bil.vergleich_stichtag) : undefined])
  const guvHref = (v: string) => (v === 'ergebnis' && bil ? href('/auswertungen/guv', { zr: 'eigen', von: bil.result.guv.von, bis: bil.result.guv.bis }) : undefined)

  /** nothing booked in the period: a note instead of a table of zeros (Bilanz and Liquidität are Stichtag reports) */
  const keinWert = (list: Knoten[]): boolean => list.every((k) => !n(k.wert) && keinWert(k.kinder) && k.konten.every((x) => !n(x.wert)))
  const leer = $derived(!!r && (tab === 'susa' ? !!su && su.rows.every((z) => !n(z.soll) && !n(z.haben)) : ['guv', 'bwa', 'kostenstellen'].includes(tab) && keinWert(knoten)))
  const wjHref = $derived(href(`/auswertungen/${tab}`, { zr: 'wj', ...spanne('wj') } as Record<string, string>))

  // ---- exports: the same query with a format, produced by the instance ----
  let menu = $state(false)
  async function exportieren(format: 'csv' | 'xlsx' | 'pdf') {
    menu = false
    const x = (await query(name, abfrage({ format }))) as { file?: Schemas['ExportDatei'] | null }
    if (!x.file) return
    const bytes = Uint8Array.from(atob(x.file.content), (c) => c.charCodeAt(0))
    speichern(new Blob([bytes], { type: x.file.media_type }), x.file.file_name)
  }
</script>

<div class="bericht-kopf">
  {#if bwa}<button type="button" class="btn" aria-pressed={alle} onclick={() => (alle = !alle)}>{t(alle ? 'au.bwa.leere.zu' : 'au.bwa.leere')}</button>{/if}
  {#if knoten.length}<button type="button" class="btn" aria-pressed={alleAuf} onclick={() => setAlle(!alleAuf)}>{t(alleAuf ? 'au.zu' : 'au.auf')}</button>{/if}
  <div class="menu">
    <button type="button" class="btn" aria-expanded={menu} onclick={() => (menu = !menu)}>{t('tabelle.export')}</button>
    {#if menu}
      <div class="menu-items">
        <button type="button" onclick={() => exportieren('csv').catch((e) => (error = e))}>CSV</button>
        <button type="button" onclick={() => exportieren('xlsx').catch((e) => (error = e))}>Excel</button>
        <button type="button" onclick={() => exportieren('pdf').catch((e) => (error = e))}>PDF</button>
      </div>
    {/if}
  </div>
</div>

<Refusal {error} />
{#if !r && !error}<p class="quiet" role="status">{t('au.laedt')}</p>{/if}
{#if leer && r}<p class="note leer" data-testid="bericht-leer">{t('au.leer', { von: datum(r.period.von), bis: datum(r.period.bis) })} <a href={wjHref}>{t('au.leer.wj')}</a></p>{/if}
{#if r?.notices.some((h) => h.code !== 'letzte_bankdaten')}<p class="note hinweise" data-testid="hinweise">{r.notices.filter((h) => h.code !== 'letzte_bankdaten').map((h) => h.text).join(' ')}</p>{/if}

{#if bil}
  <div class="seiten">
    <div><Baum eng knoten={bil.aktiva.map(baum)} cols={bilCols} bind:auf titel={t('au.aktiva')} {kontoHref} fuss={{ label: t('au.summe_aktiva'), wert: bil.summe_aktiva, vergleich: bil.summe_aktiva_vergleich }} /></div>
    <div><Baum eng knoten={bil.passiva.map(baum)} cols={bilCols} bind:auf titel={t('au.passiva')} {kontoHref} virtHref={guvHref} fuss={{ label: t('au.summe_passiva'), wert: bil.summe_passiva, vergleich: bil.summe_passiva_vergleich }} /></div>
  </div>
  <p class="check-zeile" class:attn={!bil.checked}>
    <strong data-testid="bilanz-check">{bil.checked ? t('au.check.ok') : t('au.check.fail', { amount: geld(bil.difference) })}</strong>
    <span class="betrag">{geld(bil.summe_aktiva)} = {geld(bil.summe_passiva)}</span>
    {#if guvHref('ergebnis')}<a href={guvHref('ergebnis')}>{t('au.bil.guv', { amount: geld(bil.result.wert) })}</a>{/if}
  </p>
{:else if knoten.length}
  <Baum {knoten} {cols} diff={tab !== 'kostenstellen'} bind:auf {kontoHref} fuss={kst ? { label: t('au.ergebnis'), wert: kst.cost_centers.reduce((s, k) => s + (cent(String(k.result)) ?? 0), 0), vergleich: kst.cost_centers.reduce((s, k) => s + (cent(String(k.ergebnis_vergleich)) ?? 0), 0) } : undefined} />
  {#if g && app.info?.bilanz}
    <p class="check-zeile"><span>{t('au.guv.ergebnis', { amount: geld(g.result) })}</span> <a href={href('/auswertungen/bilanz', { zr: 'eigen', von: r?.period.von, bis: r?.period.bis })}>{t('au.guv.flow.do')}</a></p>
  {/if}
{:else if kst}
  <p class="quiet">{t('kst.leer')}</p>
{/if}

{#if su}
  <div class="table">
    <table aria-label={t('tab.susa')}>
      <thead>
        <tr>
          {#if app.profi}<th scope="col">{t('kontenplan.konto')}</th>{/if}
          <th scope="col">{t('kontenplan.bezeichnung')}</th>
          <th scope="col" class="num">{t('au.eb')}</th>
          <th scope="col" class="num"><Glosse text={t('journal.soll')} /></th>
          <th scope="col" class="num"><Glosse text={t('journal.haben')} /></th>
          <th scope="col" class="num">{t('au.saldo')}</th>
        </tr>
      </thead>
      <tbody>
        {#each su.rows as z (z.konto)}
          <tr>
            {#if app.profi}<td class="mono" data-label={t('kontenplan.konto')}>{z.konto}</td>{/if}
            <td class="first"><a href={kontoHref(z.konto)}>{z.name}</a></td>
            <td class="num" data-label={t('au.eb')}><a href={kontoHref(z.konto)}><span class="m-lab">{t('au.eb')}:&nbsp;</span>{geld(z.anfangswert)}</a></td>
            <td class="num" data-label={t('journal.soll')}><a href={kontoHref(z.konto)}><span class="m-lab"><Glosse text={t('journal.soll')} imLink />:&nbsp;</span>{geld(z.soll)}</a></td>
            <td class="num" data-label={t('journal.haben')}><a href={kontoHref(z.konto)}><span class="m-lab"><Glosse text={t('journal.haben')} imLink />:&nbsp;</span>{geld(z.haben)}</a></td>
            <td class="num amount"><a href={kontoHref(z.konto)}>{geld(z.saldo)}</a></td>
          </tr>
        {/each}
      </tbody>
      <tfoot>
        <tr class="summe">
          <td colspan={app.profi ? 2 : 1}>{t('au.summe')}</td>
          <td class="betrag">{geld(su.total.anfangswert)}</td>
          <td class="betrag" data-testid="susa-soll">{geld(su.total.soll)}</td>
          <td class="betrag" data-testid="susa-haben">{geld(su.total.haben)}</td>
          <td class="betrag">{geld(su.total.saldo)}</td>
        </tr>
        {#if Number(su.vortrag)}<tr class="summe"><td colspan={app.profi ? 5 : 4}>{t('au.virt.vortrag')}</td><td class="betrag">{geld(su.vortrag)}</td></tr>{/if}
      </tfoot>
    </table>
  </div>
{/if}

{#if lq}
  <div class="liq-kopf">
    <div>
      <p class="label">{t('lq.bank')}</p>
      <p class="hero" data-testid="liq-bestand">{geld(lq.bestand.amount)}</p>
      <ul class="plain small">{#each lq.bestand.konten as k (k.konto)}<li><a href={kontoHref(k.konto)}>{app.profi ? k.konto + ' ' : ''}{k.name}</a> {geld(k.saldo)}</li>{/each}</ul>
    </div>
    {#if lq.wochen.length}<div><p class="label">{t('lq.end', { date: datum(lq.wochen.at(-1)!.bis) })}</p><p class="zweit">{geld(lq.wochen.at(-1)!.bestand)}</p></div>{/if}
  </div>
  <p class="quiet" data-testid="letzte-bankdaten">{lq.letzte_bankdaten ? t('lq.stand', { date: datum(lq.letzte_bankdaten) }) : t('lq.stand.keine')}</p>
  <div class="table">
    <table aria-label={t('tab.liquiditaet')}>
      <thead><tr><th scope="col">{t('lq.woche')}</th><th scope="col">{t('lq.was')}</th><th scope="col" class="num">{t('lq.rein')}</th><th scope="col" class="num">{t('lq.raus')}</th><th scope="col" class="num">{t('lq.steuern')}</th><th scope="col" class="num">{t('lq.bestand')}</th></tr></thead>
      <tbody>
        {#each lq.wochen as w (w.von)}
          {@const posten = lq.posten.filter((p) => p.date >= w.von && p.date <= w.bis)}
          <tr>
            <td class="first">{t('lq.ab', { date: datum(w.von) })}</td>
            <td data-label={t('lq.was')}>{#each posten as p, i (i)}{i ? ', ' : ''}<a href={p.meldung ? `#/steuern/${p.meldung}` : p.posten_id ? `#/auswertungen/offene-posten/${p.posten_id}` : undefined}>{p.text}</a>{/each}</td>
            <td class="num" data-label={t('lq.rein')}>{Number(w.eingaenge) ? geld(w.eingaenge) : ''}</td>
            <td class="num" data-label={t('lq.raus')}>{Number(w.ausgaenge) ? geld(-(cent(String(w.ausgaenge)) ?? 0)) : ''}</td>
            <td class="num" data-label={t('lq.steuern')}>{Number(w.steuern) ? geld(-(cent(String(w.steuern)) ?? 0)) : ''}</td>
            <td class="num amount">{geld(w.bestand)}</td>
          </tr>
        {/each}
      </tbody>
    </table>
  </div>
{/if}

<style>
  .bericht-kopf {
    display: flex;
    flex-wrap: wrap;
    gap: var(--s2);
    justify-content: flex-end;
    margin: calc(-1 * var(--s2)) 0 var(--s3);
  }
  .hinweise,
  .leer {
    margin-bottom: var(--s4);
  }
  .seiten {
    display: grid;
    gap: var(--s5);
  }
  @media (min-width: 1280px) {
    .seiten {
      grid-template-columns: minmax(0, 1fr) minmax(0, 1fr);
      align-items: start;
    }
  }
  .check-zeile {
    display: flex;
    flex-wrap: wrap;
    gap: var(--s2) var(--s4);
    align-items: center;
    margin-top: var(--s4);
    padding: var(--s3) var(--s4);
    border-left: 3px solid var(--accent);
    background: var(--chrome);
  }
  .check-zeile.attn {
    border-left-color: var(--attn);
  }
  td.num,
  th.num {
    text-align: right;
    font-variant-numeric: tabular-nums;
    white-space: nowrap;
  }
  td.num a {
    color: inherit;
  }
  .m-lab {
    display: none;
  }
  .liq-kopf {
    display: flex;
    flex-wrap: wrap;
    gap: var(--s5) var(--s7);
    align-items: flex-end;
    margin-bottom: var(--s3);
  }
  .hero {
    font-size: var(--fs-hero);
    font-weight: var(--fw-bold);
    line-height: 1.2;
  }
  .zweit {
    font-size: var(--fs-xl);
    font-weight: var(--fw-bold);
  }
  .label {
    color: var(--ink-2);
    font-size: var(--fs-sm);
    font-weight: var(--fw-semibold);
  }
  @media (max-width: 760px) {
    .m-lab {
      display: inline;
    }
    .bericht-kopf {
      justify-content: flex-start;
    }
  }
</style>
