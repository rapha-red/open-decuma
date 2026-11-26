<script lang="ts">
  // Einnahmen and Ausgaben > Übersicht: the sum of the Wirtschaftsjahr up to today, what is still
  // open (Forderungen or Verbindlichkeiten), the months as bars, the largest Konten and the
  // Umsatzsteuer of the running period. One query, bericht.uebersicht, so an API caller gets the
  // same figures; every block leads to the report behind it.
  import { query, type Schemas } from '../lib/api'
  import { t } from '../lib/i18n.svelte'
  import { href } from '../lib/router.svelte'
  import { cent, geld } from '../lib/buch'
  import { spanne, wjLaden, monatsEnde } from '../lib/zeitraum.svelte'
  import type { Key } from '../lib/strings'
  import { tip } from '../lib/tip'
  import Refusal from '../lib/Refusal.svelte'

  let { seite }: { seite: 'einnahmen' | 'ausgaben' } = $props()
  const ein = $derived(seite === 'einnahmen')
  let u = $state<Schemas['UebersichtAusgabe'] | null>(null)
  let error = $state<unknown>(null)
  wjLaden()
  $effect(() => {
    const z = spanne('wj')
    query('bericht.uebersicht', { von: z.von, bis: z.bis, ohne_vergleich: true }).then((x) => (u = x), (e) => (error = e))
  })
  const c = (v: string | number | null | undefined) => Math.abs(cent(v == null ? null : String(v)) ?? 0)
  // The months of the Wirtschaftsjahr so far (the answer also carries the months before it).
  const monate = $derived((u?.monate ?? []).filter((m) => !!u && m.monat >= u.zeitraum.von.slice(0, 7) && m.monat <= u.zeitraum.bis.slice(0, 7)).map((m) => ({ monat: m.monat, wert: c(ein ? m.ertrag : m.aufwand) })))
  const summe = $derived(monate.reduce((a, m) => a + m.wert, 0))
  const max = $derived(Math.max(1, ...monate.map((m) => m.wert)))
  const offen = $derived(u ? c(ein ? u.offene_posten.summe_forderungen : u.offene_posten.summe_verbindlichkeiten) : 0)
  const groesste = $derived((ein ? u?.groesste_ertraege : u?.groesste_aufwendungen) ?? [])
  const ust = $derived(u?.umsatzsteuer.find((x) => x.stand_heute) ?? null)
  const lang = () => (document.documentElement.lang === 'en' ? 'en-GB' : 'de-DE')
  const kurz = (ym: string) => new Intl.DateTimeFormat(lang(), { month: 'short' }).format(new Date(ym + '-15'))
  const langMonat = (ym: string) => new Intl.DateTimeFormat(lang(), { month: 'long', year: 'numeric' }).format(new Date(ym + '-15'))
  const k = (x: string) => `bu.${seite}.${x}` as Key
</script>

<Refusal {error} />
{#if !u && !error}<p class="quiet" role="status">{t('au.laedt')}</p>{/if}
{#if u}
  <div class="kopf">
    <a class="zahl" href={href('/auswertungen/guv', { zr: 'wj', von: u.zeitraum.von, bis: u.zeitraum.bis })} data-testid="bu-summe">
      <span class="label">{t(k('summe'), { jahr: u.zeitraum.von.slice(0, 4) })}</span>
      <span class="hero-betrag">{geld(summe)}</span>
    </a>
    <a class="zahl" href={href('/auswertungen/offene-posten', { 'f.art': ein ? 'forderung' : 'verbindlichkeit' })} data-testid="bu-offen">
      <span class="label">{t(k('offen'))}</span>
      <span class="zweit">{geld(offen)}</span>
    </a>
  </div>

  <figure class="chart">
    <figcaption class="label">{t('bu.monate')}</figcaption>
    <div class="bars" style:--n={monate.length}>
      {#each monate as m (m.monat)}
        <a class="bar" href={href('/auswertungen/guv', { zr: 'monat', von: m.monat + '-01', bis: monatsEnde(m.monat) })} aria-label={`${langMonat(m.monat)}: ${geld(m.wert)}`} use:tip={`${langMonat(m.monat)}: ${geld(m.wert)}`}><i style:height="{(m.wert / max) * 100}%"></i></a>
      {/each}
    </div>
    <div class="axis small" style:--n={monate.length}>{#each monate as m (m.monat)}<span>{kurz(m.monat)}</span>{/each}</div>
  </figure>

  <section class="block">
    <h2 class="label">{t(k('groesste'))}</h2>
    <ul class="rows top">
      {#each groesste as g (g.konto)}<li><span>{g.kategorie ?? g.bezeichnung}</span><span class="betrag">{geld(c(g.wert))}</span></li>
      {:else}<li class="quiet">{t('ch.leer')}</li>{/each}
    </ul>
  </section>

  {#if ust}
    <section class="block">
      <h2 class="label"><span use:tip={t('bu.ust.tip')}>{t('bu.ust')}</span></h2>
      <ul class="rows top">
        <li class="strong"><span>{t('bu.ust.zahllast')}</span><span class="betrag" data-testid="bu-ust">{geld(ust.zahllast)}</span></li>
      </ul>
      <p class="small quiet"><a href="#/steuern/fristen">{t('bu.ust.fristen')}</a></p>
    </section>
  {/if}
{/if}

<style>
  .kopf {
    display: flex;
    flex-wrap: wrap;
    align-items: flex-end;
    gap: var(--s4) var(--s7);
  }
  .zahl {
    display: grid;
    color: inherit;
    text-decoration: none;
  }
  .label {
    color: var(--ink-2);
    font-size: var(--fs-sm);
    font-weight: var(--fw-semibold);
  }
  .zahl .hero-betrag {
    font-size: 2rem;
  }
  .zweit {
    font-size: var(--fs-title);
    font-weight: var(--fw-bold);
    font-variant-numeric: tabular-nums;
  }
  .chart {
    margin: var(--s5) 0 0;
    max-width: 620px;
  }
  .bars,
  .axis {
    display: grid;
    grid-template-columns: repeat(var(--n), 1fr);
    gap: var(--s2);
  }
  .bars {
    height: 110px;
    align-items: end;
    border-bottom: 1px solid var(--line);
  }
  .bar {
    display: flex;
    align-items: flex-end;
    height: 100%;
  }
  .bar i {
    display: block;
    width: 100%;
    min-height: 2px;
    border-radius: 2px 2px 0 0;
    background: color-mix(in srgb, var(--ink) 24%, var(--bg));
  }
  .bar:hover i,
  .bar:focus-visible i {
    background: var(--accent);
  }
  .axis {
    text-align: center;
    padding-top: var(--s1);
  }
  .block {
    margin-top: var(--s5);
  }
  .top {
    max-width: 620px;
  }
  .top li {
    display: flex;
    justify-content: space-between;
    gap: var(--s3);
    min-height: 40px;
    align-items: center;
    border-bottom: var(--hairline);
  }
</style>
