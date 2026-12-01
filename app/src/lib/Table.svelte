<script lang="ts" module>
  export type Col<T> = {
    key: string
    label: string
    tip?: string
    sort?: boolean
    /** One select per categorical filter: value and label. */
    options?: [string, string][]
    /** The column holds the date the time range filters on. */
    date?: boolean
    /** A filter over many values: a text field with the values as suggestions (combobox). */
    combo?: boolean
    /** A filter only, without a column of its own. */
    hidden?: boolean
    /** The naming cell of the row (first line on the phone); default the first column. */
    main?: boolean
    /** An amount: right aligned, head and cells. */
    num?: boolean
    value: (row: T) => string
  }
  /** The one parameter schema of list queries: text, time range, categorical filters, sorting, paging. */
  export type ListParams = {
    q?: string
    von?: string
    bis?: string
    filter: Record<string, string | string[]>
    sort?: string
    seite: number
    pro: number
  }
  /** `roh` is the answer as it came, for what a list adds (the sums of the Journal). */
  export type Page<T> = { rows: T[]; gesamt: number; gefiltert: number; roh?: unknown }
</script>

<script lang="ts" generics="T">
  // The one table for every list. Filters, sorting and page live in the URL query, so a filtered
  // view is a link and survives a reload; the rows come from the list query with the same params.
  import type { Snippet } from 'svelte'
  import { t } from './i18n.svelte'
  import { route, setQuery } from './router.svelte'
  import { tip } from './tip'
  import Refusal from './Refusal.svelte'
  import Icon from './Icon.svelte'
  import Glosse from './Glosse.svelte'
  import { liste as laden, csv as exportieren, datei, type ListName } from './liste'
  import { heute } from './mandant'

  let {
    label,
    columns,
    liste,
    csv,
    actions,
    cell,
    reload = 0,
    onpage,
    fest = {},
    exporte = [],
    foot,
    bis,
    gruppe,
  }: {
    label: string
    columns: Col<T>[]
    /** The list query the rows come from, with the URL filters as its parameters. */
    liste: ListName
    /** File name of the CSV export; a technical list has none and no export menu. */
    csv?: string
    actions?: Snippet<[T]>
    cell?: Snippet<[T, Col<T>]>
    reload?: number
    onpage?: (p: Page<T>, params: ListParams) => void
    /** Filters the screen sets itself (a tab), on top of those in the URL. */
    fest?: Record<string, string | string[]>
    /** Further entries of the export menu (label, action). */
    exporte?: [string, () => Promise<unknown>][]
    /** A footer row over everything the filters show (sums), with the answer of the list. */
    foot?: Snippet<[Page<T>]>
    /** The day a list as of a day is computed for (its Stichtag); a list without a date column. */
    bis?: string
    /** Rows that belong together (the items of one statement entry): a heading row once before them. */
    gruppe?: (row: T) => { key: string; text: string } | null
  } = $props()

  const q = $derived(route.query)
  const dateCol = $derived(columns.find((c) => c.date))
  const shown = $derived(columns.filter((c) => !c.hidden))
  /** The amount that stands right of the name on the phone: the last amount column. */
  const amount = $derived(shown.filter((c) => c.num).at(-1)?.key)
  const iso = (d: Date) => `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, '0')}-${String(d.getDate()).padStart(2, '0')}`
  function range(zeit: string | undefined): [string?, string?] {
    // the instance's today, not the browser's
    const [y, m, d] = heute().split('-').map(Number)
    const now = new Date(y, m - 1, d)
    if (zeit === 'monat') return [iso(new Date(now.getFullYear(), now.getMonth(), 1)), iso(now)]
    if (zeit === 'quartal') {
      const s = Math.floor(now.getMonth() / 3) * 3 - 3
      return [iso(new Date(now.getFullYear(), s, 1)), iso(new Date(now.getFullYear(), s + 3, 0))]
    }
    if (zeit === 'jahr') return [iso(new Date(now.getFullYear(), 0, 1)), iso(now)]
    if (zeit === 'eigen') return [q.von, q.bis]
    return []
  }
  const params = $derived<ListParams>({
    q: q.q || undefined,
    von: range(q.zeit)[0],
    bis: range(q.zeit)[1] ?? bis,
    filter: { ...Object.fromEntries(Object.entries(q).filter(([k, v]) => k.startsWith('f.') && v).map(([k, v]) => [k.slice(2), v])), ...fest },
    sort: q.sort || undefined,
    seite: Math.max(1, Number(q.seite) || 1),
    pro: [25, 50, 100].includes(Number(q.pro)) ? Number(q.pro) : 25,
  })
  const active = $derived(Object.keys(params.filter).length - Object.keys(fest).length + (params.q ? 1 : 0) + (q.zeit ? 1 : 0))

  let page = $state<Page<T> | null>(null)
  let error = $state<unknown>(null)
  // Only the answer to the latest parameters counts: an earlier request that answers later (a
  // default sort set right after the first load) must not replace it.
  let lauf = 0
  $effect(() => {
    const p = params
    void reload
    const n = ++lauf
    laden<T>(liste, p).then(
      (r) => n === lauf && ((page = r), (error = null), onpage?.(r, p)),
      (e) => n === lauf && (error = e),
    )
  })

  // A changed filter starts on page one.
  const filter = (patch: Record<string, string | undefined>) => setQuery({ ...patch, seite: undefined })
  function sortBy(key: string) {
    const next = params.sort === key ? '-' + key : params.sort === '-' + key ? undefined : key
    filter({ sort: next })
  }
  const reset = () => setQuery(Object.fromEntries(Object.keys(q).filter((k) => k === 'q' || k === 'zeit' || k === 'von' || k === 'bis' || k.startsWith('f.') || k === 'seite').map((k) => [k, undefined])))
  const ariaSort = (key: string) => (params.sort === key ? 'ascending' : params.sort === '-' + key ? 'descending' : undefined)
  let filterSheet: HTMLDialogElement
  let menu = $state(false)
  const pages = $derived(page ? Math.max(1, Math.ceil(page.gefiltert / params.pro)) : 1)
</script>

{#snippet filters(prefix: string)}
  {#if dateCol}
    <label class="field inline">
      <span class:sr={prefix === 'd'}>{t('tabelle.zeitraum')}</span>
      <select value={q.zeit ?? ''} onchange={(e) => filter({ zeit: e.currentTarget.value || undefined })}>
        <option value="">{t('tabelle.zeit.alle')}</option>
        <option value="monat">{t('tabelle.zeit.monat')}</option>
        <option value="quartal">{t('tabelle.zeit.quartal')}</option>
        <option value="jahr">{t('tabelle.zeit.jahr')}</option>
        <option value="eigen">{t('tabelle.zeit.eigen')}</option>
      </select>
    </label>
    {#if q.zeit === 'eigen'}
      <label class="field inline"><span>{t('tabelle.von')}</span><input type="date" value={q.von ?? ''} onchange={(e) => filter({ von: e.currentTarget.value })} /></label>
      <label class="field inline"><span>{t('tabelle.bis')}</span><input type="date" value={q.bis ?? ''} onchange={(e) => filter({ bis: e.currentTarget.value })} /></label>
    {/if}
  {/if}
  {#each columns.filter((c) => c.options) as c (c.key)}
    <label class="field inline">
      <span class:sr={prefix === 'd'}>{c.label}</span>
      {#if c.combo}
        <input id={`${prefix}-f-${c.key}`} list={`${prefix}-l-${c.key}`} placeholder={`${c.label}: ${t('tabelle.alle')}`} value={q['f.' + c.key] ?? ''} onchange={(e) => filter({ ['f.' + c.key]: e.currentTarget.value.split(' ')[0] || undefined })} />
        <datalist id={`${prefix}-l-${c.key}`}>{#each c.options! as [v, l]}<option value={v}>{l}</option>{/each}</datalist>
      {:else}
        <select id={`${prefix}-f-${c.key}`} value={q['f.' + c.key] ?? ''} onchange={(e) => filter({ ['f.' + c.key]: e.currentTarget.value || undefined })}>
          <option value="">{c.label}: {t('tabelle.alle')}</option>
          {#each c.options! as [v, l]}<option value={v}>{l}</option>{/each}
        </select>
      {/if}
    </label>
  {/each}
{/snippet}

<div class="table">
  <div class="toolbar">
    <input class="search" type="search" aria-label={t('tabelle.suchen', { liste: label })} placeholder={t('tabelle.suchen.platzhalter')} value={q.q ?? ''} oninput={(e) => filter({ q: e.currentTarget.value || undefined })} />
    <div class="filters-inline">{@render filters('d')}</div>
    <button type="button" class="btn filter-btn" onclick={() => filterSheet.showModal()}>{t('tabelle.filter')}{active ? ` (${active})` : ''}</button>
    {#if active && page}<button type="button" class="link-btn" onclick={reset}>{t('tabelle.zuruecksetzen')}</button>{/if}
    {#if page}<span class="quiet treffer" aria-live="polite">{active ? t('tabelle.n_von_m', { n: page.gefiltert, m: page.gesamt }) : t('tabelle.n', { n: page.gesamt })}</span>{/if}
    {#if csv}
      <div class="menu">
        <button type="button" class="btn" aria-expanded={menu} onclick={() => (menu = !menu)}>{t('tabelle.export')}</button>
        {#if menu}
          <div class="menu-items">
            <button type="button" onclick={() => ((menu = false), exportieren(liste, params, csv!).catch((e) => (error = e)))}>CSV</button>
            <button type="button" onclick={() => ((menu = false), datei(liste, params, 'xlsx').catch((e) => (error = e)))}>Excel</button>
            <button type="button" onclick={() => ((menu = false), datei(liste, params, 'pdf').catch((e) => (error = e)))}>PDF</button>
            {#each exporte as [label, fn] (label)}<button type="button" onclick={() => ((menu = false), fn().catch((e) => (error = e)))}>{label}</button>{/each}
          </div>
        {/if}
      </div>
    {/if}
  </div>

  <Refusal {error} />

  {#if page}
    <table aria-label={label}>
      <thead>
        <tr>
          {#each shown as c (c.key)}
            <th scope="col" class:num={c.num} aria-sort={ariaSort(c.key)}>
              {#if c.sort}
                <button type="button" class="th-btn" onclick={() => sortBy(c.key)} use:tip={c.tip}>
                  {c.label}<span class="sort" class:on={!!ariaSort(c.key)}><Icon name={ariaSort(c.key) === 'descending' ? 'down' : 'up'} size={14} /></span>
                </button>
              {:else}<span use:tip={c.tip}>{c.label}</span>{/if}
            </th>
          {/each}
          {#if actions}<th scope="col"><span class="sr">{t('tabelle.aktion')}</span></th>{/if}
        </tr>
      </thead>
      <tbody>
        {#each page.rows as row, i (i)}
          {@const g = gruppe?.(row)}
          {#if g && gruppe?.(page.rows[i - 1] as T)?.key !== g.key}
            <tr class="gruppe" data-testid="eintrag"><th scope="rowgroup" colspan={shown.length + (actions ? 1 : 0)}>{g.text}</th></tr>
          {/if}
          <tr class:teil={!!g}>
            {#each shown as c, j (c.key)}
              <td data-label={c.label} class:num={c.num} class:amount={c.key === amount} class:first={shown.some((x) => x.main) ? !!c.main : j === 0}>{#if cell}{@render cell(row, c)}{:else}<Glosse text={c.value(row)} />{/if}</td>
            {/each}
            {#if actions}<td class="act">{@render actions(row)}</td>{/if}
          </tr>
        {/each}
      </tbody>
      {#if foot}<tfoot>{@render foot(page)}</tfoot>{/if}
    </table>
    {#if page.gefiltert > 25}
      <div class="pager">
        <span class="quiet">{t('tabelle.bereich', { a: (params.seite - 1) * params.pro + 1, b: Math.min(params.seite * params.pro, page.gefiltert), n: page.gefiltert })}</span>
        <label class="field inline"><span class="sr">{t('tabelle.pro')}</span>
          <select value={String(params.pro)} onchange={(e) => setQuery({ pro: e.currentTarget.value, seite: undefined })}>
            <option>25</option><option>50</option><option>100</option>
          </select>
        </label>
        <button type="button" class="btn" disabled={params.seite <= 1} onclick={() => setQuery({ seite: String(params.seite - 1) })}>{t('tabelle.zurueck')}</button>
        <span>{t('tabelle.seite', { x: params.seite, y: pages })}</span>
        <button type="button" class="btn" disabled={params.seite >= pages} onclick={() => setQuery({ seite: String(params.seite + 1) })}>{t('tabelle.weiter')}</button>
      </div>
    {/if}
  {/if}
</div>

<dialog class="sheet bottom" bind:this={filterSheet} aria-labelledby="filter-title">
  <div class="sheet-head"><h2 id="filter-title">{t('tabelle.filter')}</h2></div>
  <div class="sheet-body">
    <label class="field">
      <span>{t('tabelle.sortieren')}</span>
      <select value={params.sort ?? ''} onchange={(e) => filter({ sort: e.currentTarget.value || undefined })}>
        <option value="">{t('tabelle.unsortiert')}</option>
        {#each columns.filter((c) => c.sort) as c (c.key)}
          <option value={c.key}>{c.label} {t('tabelle.aufsteigend')}</option>
          <option value={'-' + c.key}>{c.label} {t('tabelle.absteigend')}</option>
        {/each}
      </select>
    </label>
    {@render filters('p')}
  </div>
  <div class="sheet-foot">
    <button type="button" class="btn" onclick={reset}>{t('tabelle.zuruecksetzen')}</button>
    <button type="button" class="btn primary" onclick={() => filterSheet.close()}>{t('tabelle.anzeigen', { n: page?.gefiltert ?? 0 })}</button>
  </div>
</dialog>
