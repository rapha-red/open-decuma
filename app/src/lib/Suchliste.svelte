<script lang="ts">
  // The one search as a component (#238): the field and the hits grouped by kind, live while typing
  // (one query per pause), keyboard alone: arrow keys move, Enter opens, Escape closes the overlay.
  // Used by the overlay (Ctrl/Cmd+K), the page #/suche; the Startseite field asks the same query.
  import { untrack } from 'svelte'
  import { query, type Schemas } from './api'
  import { t, datum } from './i18n.svelte'
  import { go } from './router.svelte'
  import { geld } from './buch'
  import type { Key } from './strings'
  import Icon from './Icon.svelte'
  import { such } from './suche.svelte'
  import { sucheZiel } from './startseite.svelte'

  type Hit = Schemas['Treffer']
  let { q = '', overlay = false }: { q?: string; overlay?: boolean } = $props()
  let text = $state(untrack(() => q))
  let r = $state<Schemas['SucheAusgabe'] | null>(null)
  let mehr = $state<Record<string, Hit[]>>({})
  let aktiv = $state(0)
  let feld = $state<HTMLInputElement>()
  const frage = $derived(text.trim())

  $effect(() => {
    const f = frage
    r = null
    mehr = {}
    aktiv = 0
    if (f.length < 2) return
    // a late answer of an earlier text is dropped
    const warte = setTimeout(() => query('search', { text: f }).then((x) => frage === f && (r = x), () => {}), 200)
    return () => clearTimeout(warte)
  })
  $effect(() => feld?.focus())

  const gruppen = $derived((r?.groups ?? []).map((g) => ({ ...g, zeigen: mehr[g.kind] ?? g.hits })))
  const flach = $derived(gruppen.flatMap((g) => g.zeigen))
  /** A section of Wissen opens its published address in a new tab; without one it is text only. */
  const extern = (h: Hit) => /^https?:\/\//.test(h.href)
  const ziel = (h: Hit) => (h.kind === 'knowledge' ? (extern(h) ? h.href : undefined) : sucheZiel(h.href))

  function oeffne(h: Hit) {
    const z = ziel(h)
    if (!z) return
    if (extern(h)) return void window.open(z, '_blank', 'noopener')
    such.offen = false
    go(z.slice(1))
  }
  function taste(e: KeyboardEvent) {
    if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
      e.preventDefault()
      if (!flach.length) return
      aktiv = (aktiv + (e.key === 'ArrowDown' ? 1 : flach.length - 1)) % flach.length
      document.getElementById('treffer-' + aktiv)?.scrollIntoView({ block: 'nearest' })
    } else if (e.key === 'Enter') {
      e.preventDefault()
      if (flach[aktiv]) oeffne(flach[aktiv])
    } else if (e.key === 'Escape' && overlay) {
      such.offen = false
    }
  }
  async function alle(kind: string, n: number) {
    const x = await query('search', { text: frage, kind, je_art: Math.min(100, n) })
    mehr[kind] = x.groups.find((g) => g.kind === kind)?.hits ?? []
  }
  const unter = (h: Hit) => (h.command ? t('su.funktion') : h.date ? datum(h.date) : h.kind === 'knowledge' ? t('su.g.knowledge') : '')
</script>

<div class="suchliste" class:overlay>
  <div class="feld">
    <Icon name="suche" size={18} />
    <label class="sr" for="suche-feld">{t('su.title')}</label>
    <input
      id="suche-feld"
      type="search"
      bind:this={feld}
      bind:value={text}
      placeholder={t('su.ph')}
      autocomplete="off"
      role="combobox"
      aria-expanded={flach.length > 0}
      aria-controls="suche-treffer"
      aria-autocomplete="list"
      aria-activedescendant={flach.length ? 'treffer-' + aktiv : undefined}
      onkeydown={taste}
    />
    {#if overlay}<button type="button" class="esc" onclick={() => (such.offen = false)} aria-label={'Esc ' + t('su.schliessen')}>Esc</button>{/if}
  </div>

  <div class="treffer" id="suche-treffer" role="listbox" aria-label={t('su.title')}>
    {#if frage.length < 2}
      <p class="small quiet leer">{t('su.leer')}</p>
    {:else if r && !gruppen.length}
      <div class="leer" data-testid="such-leer">
        <p><strong>{t('su.none', { q: frage })}</strong></p>
        <p class="small quiet">{t('su.leer')}</p>
      </div>
    {:else}
      {#each gruppen as g (g.kind)}
        <p class="gruppe" role="presentation">{t(`su.g.${g.kind}` as Key)} <span class="quiet">{g.count}</span></p>
        {#each g.zeigen as h (h.href + h.zeile)}
          {@const i = flach.indexOf(h)}
          <a
            id={'treffer-' + i}
            class="zeile"
            class:aktiv={i === aktiv}
            role="option"
            aria-selected={i === aktiv}
            href={ziel(h)}
            target={extern(h) ? '_blank' : undefined}
            rel={extern(h) ? 'noopener' : undefined}
            tabindex="-1"
            onpointermove={() => (aktiv = i)}
            onclick={() => (such.offen = false)}
          >
            <span class="text"><span class="t">{h.zeile}</span><span class="small quiet">{unter(h)}</span></span>
            <span class="num small">{h.amount != null ? geld(h.amount) : ''}{#if extern(h)}&nbsp;↗{/if}</span>
          </a>
        {/each}
        {#if g.count > g.zeigen.length}<button type="button" class="link-btn mehr" onclick={() => alle(g.kind, g.count).catch(() => {})}>{t('su.alle', { n: g.count })}</button>{/if}
      {/each}
    {/if}
  </div>
  {#if overlay}<p class="fuss small quiet" aria-hidden="true"><span><kbd>↑</kbd><kbd>↓</kbd> {t('su.wahl')}</span><span><kbd>↵</kbd> {t('su.oeffnen')}</span><span><kbd>Esc</kbd> {t('su.schliessen')}</span></p>{/if}
</div>

<style>
  .suchliste {
    display: grid;
    gap: var(--s3);
  }
  .feld {
    display: flex;
    align-items: center;
    gap: var(--s2);
    padding: 0 var(--s3);
    border: var(--hairline);
    border-radius: var(--r);
    background: var(--bg);
    color: var(--ink-2);
  }
  .feld:focus-within {
    border-color: var(--accent);
    outline: var(--focus-ring);
  }
  /* [type] lifts it over the base rule of every input (border and padding) */
  .feld input[type='search'] {
    flex: 1;
    min-width: 0;
    min-height: 44px;
    padding: 0;
    border: 0;
    outline: none;
    background: transparent;
    font-size: 1rem; /* 16 px: no zoom on focus in iOS */
    color: var(--ink);
  }
  .esc,
  kbd {
    padding: 0 5px;
    border: var(--hairline);
    border-radius: 4px;
    background: var(--chrome);
    font: inherit;
    font-size: var(--fs-xs);
    color: var(--ink-2);
  }
  .esc {
    cursor: pointer;
  }
  .treffer {
    display: grid;
    align-content: start;
    gap: 1px;
  }
  .overlay .treffer {
    max-height: min(60vh, 520px);
    overflow: auto;
  }
  .gruppe {
    margin: 0;
    padding: var(--s3) var(--s2) var(--s1);
    font-size: var(--fs-sm);
    font-weight: var(--fw-semibold);
    color: var(--ink-2);
  }
  .gruppe:first-child {
    padding-top: 0;
  }
  .zeile {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: var(--s4);
    min-height: 44px;
    padding: var(--s1) var(--s2);
    border-radius: var(--r);
    color: var(--ink);
    text-decoration: none;
  }
  .zeile:not([href]) {
    cursor: default;
  }
  .zeile.aktiv {
    background: var(--chrome);
  }
  .text {
    display: flex;
    flex-wrap: wrap;
    align-items: baseline;
    gap: 2px var(--s3);
    min-width: 0;
  }
  .t {
    font-weight: var(--fw-semibold);
    overflow-wrap: anywhere;
  }
  .num {
    flex: none;
    font-variant-numeric: tabular-nums;
  }
  .mehr {
    justify-self: start;
    padding: var(--s1) var(--s2);
  }
  .leer {
    display: grid;
    gap: var(--s1);
    margin: 0;
    padding: var(--s2);
  }
  .leer p {
    margin: 0;
  }
  .fuss {
    display: flex;
    flex-wrap: wrap;
    gap: var(--s4);
    margin: 0;
    padding-top: var(--s2);
    border-top: var(--hairline);
  }
  @media (max-width: 760px) {
    .fuss {
      display: none;
    }
    .overlay .treffer {
      max-height: none;
    }
  }
</style>
