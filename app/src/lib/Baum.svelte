<script lang="ts" module>
  /** A position of a report tree as the instance returns it (Bilanz, GuV, BWA, Kostenstellen). */
  export type KontoWert = { konto?: string | null; bezeichnung: string; wert: string | number; vergleich: string | number; virtuell?: string | null }
  export type Knoten = { id: string; bezeichnung: string; wert: string | number; vergleich: string | number; summe?: boolean; kinder: Knoten[]; konten: KontoWert[]; davon?: KontoWert | null }
  export const ids = (list: Knoten[]): string[] => list.flatMap((k) => [k.id, ...ids(k.kinder)])
</script>

<script lang="ts">
  // A report as a tree: a position expands to its sub-positions and then to its Konten, with the
  // value on every level and the comparison beside it. A Konto opens its sheet (the drill-down).
  import { app } from './app.svelte'
  import { t } from './i18n.svelte'
  import { geld } from './buch'
  import Icon from './Icon.svelte'

  let {
    knoten,
    cols,
    diff = false,
    eng = false,
    auf = $bindable({}),
    titel,
    kontoHref,
    virtHref,
    fuss,
  }: {
    knoten: Knoten[]
    /** Column heads: the value and the comparison (none without a comparison). */
    cols: [string, string?]
    /** A third column with the change against the comparison. */
    diff?: boolean
    /** Two trees side by side (Bilanz): the comparison stands under the value, so the position keeps the width. */
    eng?: boolean
    /** Open positions by id; shared by the trees of one report, so "Alle aufklappen" reaches all. */
    auf?: Record<string, boolean>
    titel?: string
    kontoHref: (konto: string, pos: Knoten) => string
    virtHref?: (virtuell: string) => string | undefined
    fuss?: { label: string; wert: string | number; vergleich: string | number }
  } = $props()

  const kann = (k: Knoten) => k.kinder.length > 0 || k.konten.length > 0
  /** Positions with sub-positions start open, so the Gliederung shows; Konten appear on demand. */
  const offen = (k: Knoten) => auf[k.id] ?? k.kinder.length > 0
  const n = $derived(1 + (cols[1] != null ? 1 : 0) + (diff ? 1 : 0))
  const differenz = (a: string | number, b: string | number) => (a === '' ? '' : Math.round(Number(a) * 100) - Math.round(Number(b) * 100))
</script>

{#snippet werte(wert: string | number, vergleich: string | number)}
  <span role="cell" class="num wert">{geld(wert)}</span>
  {#if cols[1] != null}<span role="cell" class="num vgl"><span class="m-lab">{cols[1]}:&nbsp;</span>{geld(vergleich)}</span>{/if}
  {#if diff}<span role="cell" class="num vgl"><span class="m-lab">{t('au.diff')}:&nbsp;</span>{geld(differenz(wert, vergleich))}</span>{/if}
{/snippet}

{#snippet konto(k: KontoWert, pos: Knoten, tiefe: number)}
  {@const ziel = k.virtuell ? virtHref?.(k.virtuell) : k.konto ? kontoHref(k.konto, pos) : undefined}
  {#if ziel}
    <a class="tr konto" role="row" href={ziel} style="--d: {tiefe}">
      <span role="cell" class="first">{#if app.profi && k.konto}<span class="mono">{k.konto}</span> {/if}{k.bezeichnung}</span>
      {@render werte(k.wert, k.vergleich)}
    </a>
  {:else}
    <div class="tr konto" role="row" style="--d: {tiefe}"><span role="cell" class="first">{k.bezeichnung}</span>{@render werte(k.wert, k.vergleich)}</div>
  {/if}
{/snippet}

{#snippet zweig(k: Knoten, tiefe: number)}
  {#if k.summe}
    <div class="tr sum" role="row" style="--d: {tiefe}"><span role="cell" class="first">{k.bezeichnung}</span>{@render werte(k.wert, k.vergleich)}</div>
  {:else}
    <div class="tr pos" class:top={tiefe === 0} role="row" style="--d: {tiefe}">
      <span role="cell" class="first">
        {#if kann(k)}
          <button type="button" class="tog" aria-expanded={offen(k)} aria-label={t('au.toggle', { was: k.bezeichnung })} onclick={() => (auf[k.id] = !offen(k))}><Icon name={offen(k) ? 'down' : 'right'} size={14} /></button>
        {:else}<span class="tog"></span>{/if}<span>{k.bezeichnung.replaceAll('/', '/​')}</span>
      </span>
      {@render werte(k.wert, k.vergleich)}
    </div>
    {#if k.davon}<div class="tr konto davon" role="row" style="--d: {tiefe + 1}"><span role="cell" class="first">{k.davon.bezeichnung}</span>{@render werte(k.davon.wert, k.davon.vergleich)}</div>{/if}
    {#if offen(k)}
      {#each k.kinder as c (c.id)}{@render zweig(c, tiefe + 1)}{/each}
      {#each k.konten as x, i (i)}{@render konto(x, k, tiefe + 1)}{/each}
    {/if}
  {/if}
{/snippet}

{#if titel}<h2 class="seite-titel">{titel}</h2>{/if}
<div class="baum" class:eng={eng && cols[1] != null && !diff} role="table" aria-label={titel ?? cols[0]} style="--cols: minmax(0, 1fr) repeat({n}, minmax(0, 140px))">
  <div class="tr th" role="row">
    <span role="columnheader">{t('au.pos')}</span>
    <span role="columnheader" class="num">{cols[0]}</span>
    {#if cols[1] != null}<span role="columnheader" class="num">{cols[1]}</span>{/if}
    {#if diff}<span role="columnheader" class="num">{t('au.diff')}</span>{/if}
  </div>
  {#each knoten as k (k.id)}{@render zweig(k, 0)}{/each}
  {#if fuss}<div class="tr sum" role="row"><span role="cell" class="first">{fuss.label}</span>{@render werte(fuss.wert, fuss.vergleich)}</div>{/if}
</div>

<style>
  .davon {
    font-style: italic;
  }
  .seite-titel {
    margin: 0 0 var(--s2);
    font-size: var(--fs-lg);
  }
  .baum {
    display: grid;
    font-size: var(--fs-md);
  }
  .tr {
    display: grid;
    grid-template-columns: var(--cols);
    gap: var(--s3);
    align-items: center;
    min-height: 40px;
    padding: 0 var(--s2);
    border-bottom: var(--hairline);
    color: inherit;
    text-decoration: none;
  }
  .th {
    color: var(--ink-2);
    font-size: var(--fs-xs);
    font-weight: var(--fw-semibold);
    background: var(--chrome);
  }
  .first {
    display: flex;
    align-items: center;
    min-width: 0;
    padding-left: calc(var(--d, 0) * 22px);
    overflow-wrap: break-word;
    hyphens: auto;
  }
  .pos > .first {
    font-weight: var(--fw-semibold);
  }
  .top > .first,
  .top > .wert,
  .sum > .first,
  .sum > .wert {
    font-weight: var(--fw-bold);
  }
  .konto {
    font-size: var(--fs-sm);
  }
  .konto > .first {
    display: block;
    padding-left: calc(var(--d, 0) * 22px + 22px);
  }
  a.konto:hover {
    background: var(--chrome);
  }
  a.konto .wert {
    text-decoration: underline;
    text-decoration-color: var(--dot);
    text-underline-offset: 3px;
  }
  .num {
    text-align: right;
    font-variant-numeric: tabular-nums;
    white-space: nowrap;
  }
  .vgl {
    color: var(--ink-2);
  }
  .m-lab {
    display: none;
  }
  .tog {
    display: inline-grid;
    place-items: center;
    flex: none;
    width: 22px;
    height: 24px;
    padding: 0;
    border: 0;
    background: none;
    color: var(--ink-2);
    cursor: pointer;
  }
  @media (min-width: 761px) {
    .eng .tr {
      grid-template-columns: minmax(0, 1fr) 112px;
      gap: 0 var(--s3);
    }
    .eng .tr > .first,
    .eng .th > :first-child {
      grid-row: span 2;
      padding-top: var(--s1);
      padding-bottom: var(--s1);
      align-self: center;
    }
    .eng .first {
      padding-left: calc(var(--d, 0) * 12px);
    }
    .eng .konto > .first {
      padding-left: calc(var(--d, 0) * 12px + 22px);
    }
    .eng .tr:not(.th) > .vgl {
      font-size: var(--fs-xs);
    }
  }
  /* The phone: the label over the full width, the value right of it, comparison and change below. */
  @media (max-width: 760px) {
    .tr {
      grid-template-columns: minmax(0, 1fr) auto;
      gap: 2px var(--s3);
      min-height: 44px;
      padding: var(--s1) 0;
    }
    .th > :nth-child(n + 3) {
      display: none;
    }
    .first {
      padding-left: calc(var(--d, 0) * 12px);
    }
    .konto > .first {
      padding-left: calc(var(--d, 0) * 12px + 22px);
    }
    .tog {
      width: 32px;
      height: 44px;
      margin: -10px 0 -10px -6px;
    }
    .vgl {
      grid-column: 1 / -1;
      text-align: left;
      font-size: var(--fs-xs);
      padding-left: calc(var(--d, 0) * 12px + 22px);
    }
    .m-lab {
      display: inline;
    }
  }
</style>
