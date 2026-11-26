<script lang="ts">
  // The one search of the shell (`#/suche/<text>`): one query per submitted text over Vorgänge,
  // Belege and Buchungen, grouped by kind, one line and a link each. It only searches. Five hits per
  // kind, then "Alle n anzeigen" asks that kind again with more.
  import { untrack } from 'svelte'
  import { query, type Schemas } from '../lib/api'
  import { t, datum } from '../lib/i18n.svelte'
  import { seg, go } from '../lib/router.svelte'
  import { geld } from '../lib/buch'
  import type { Key } from '../lib/strings'
  import Refusal from '../lib/Refusal.svelte'
  import Crumbs from '../lib/Crumbs.svelte'
  import { sucheZiel as ziel } from '../lib/startseite.svelte'

  const s = $derived(seg())
  const frage = $derived(decodeURIComponent(s[1] ?? '').trim())
  let text = $state(untrack(() => frage))
  let r = $state<Schemas['SucheAusgabe'] | null>(null)
  let mehr = $state<Record<string, Schemas['Gruppe']>>({})
  let error = $state<unknown>(null)
  $effect(() => {
    const f = frage
    r = null
    mehr = {}
    error = null
    if (f.length >= 2) query('search', { text: f }).then((x) => (r = x), (e) => (error = e))
  })
  async function alle(g: Schemas['Gruppe']) {
    const x = await query('search', { text: frage, art: g.art, je_art: Math.min(100, g.anzahl) })
    const voll = x.gruppen.find((y) => y.art === g.art)
    if (voll) mehr[g.art] = voll
  }
  const n = $derived(r?.gruppen.reduce((a, g) => a + g.anzahl, 0) ?? 0)
  const was = $derived(r ? t('su.was', { felder: r.durchsucht.map((d) => t(`su.g.${d.art}` as Key)).join(', ') }) : '')
</script>

<section class="page">
  <Crumbs trail={[[t('nav.startseite'), '#/startseite']]} current={t('su.title')} />
  <div class="page-head"><h1>{t('su.title')}</h1></div>
  <form
    class="bar"
    role="search"
    onsubmit={(e) => {
      e.preventDefault()
      go('/suche/' + encodeURIComponent(text.trim()))
    }}
  >
    <label class="sr" for="su-q">{t('su.title')}</label>
    <!-- svelte-ignore a11y_autofocus (the empty search page is the field: the phone opens it from the search icon) -->
    <input id="su-q" type="search" bind:value={text} placeholder={t('su.ph')} autocomplete="off" autofocus={!frage} />
    <button class="btn primary">{t('su.title')}</button>
  </form>
  <Refusal {error} />
  <p class="quiet small" aria-live="polite" data-testid="such-stand">
    {#if frage && frage.length < 2}{t('su.min')}{:else if r && !n}{t('su.none', { q: frage })} {was}{:else if r}{t('su.n', { n, q: frage })}{/if}
  </p>

  {#each r?.gruppen ?? [] as g (g.art)}
    {@const voll = mehr[g.art] ?? g}
    <section class="gruppe-block">
      <h2 class="list-head"><span>{t(`su.g.${g.art}` as Key)}</span> <span class="quiet">{g.anzahl}</span></h2>
      <ul class="plain treffer rows">
        {#each voll.treffer as x (x.id)}
          <li>
            <a class="zeile" href={ziel(x.href)}>{x.zeile}</a>
            <span class="quiet small">{x.datum ? datum(x.datum) : ''}</span>
            <span class="betrag">{x.betrag != null ? geld(x.betrag) : ''}</span>
          </li>
        {/each}
      </ul>
      {#if g.anzahl > voll.treffer.length}<p><button type="button" class="link-btn" onclick={() => alle(g).catch((e) => (error = e))}>{t('su.alle', { n: g.anzahl })}</button></p>{/if}
    </section>
  {/each}
</section>

<style>
  .bar {
    display: flex;
    gap: var(--s2);
    max-width: 620px;
  }
  .bar input {
    flex: 1;
    min-width: 0;
  }
  .gruppe-block {
    margin-top: var(--s5);
  }
  .zeile {
    font-weight: var(--fw-semibold);
  }
  .treffer li {
    display: grid;
    grid-template-columns: minmax(0, 1fr) 140px 130px;
    gap: var(--s3);
    align-items: center;
    min-height: 44px;
    border-bottom: var(--hairline);
  }
  @media (max-width: 760px) {
    .zeile {
    font-weight: var(--fw-semibold);
  }
  .treffer li {
      grid-template-columns: minmax(0, 1fr) auto;
    }
    .treffer li > :first-child {
      grid-column: 1 / -1;
    }
  }
</style>
