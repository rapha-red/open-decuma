<script lang="ts">
  // Hinweise of the Unternehmen: what the engine computes by rule from the books, each
  // with the place it comes from one step away. A Hinweis decides nothing.
  // Today these are the notes of the open Meldungen and of the checks of the Jahresabschluss.
  import { query } from '../lib/api'
  import { t } from '../lib/i18n.svelte'
  import { geld } from '../lib/buch'
  import Refusal from '../lib/Refusal.svelte'

  type H = { code: string; text: string; betrag: string | number | null; anzahl: number; href: string; von: string }
  let liste = $state<H[] | null>(null)
  let error = $state<unknown>(null)

  // The notices of attention.list: the instance groups the same note of several periods into one.
  query('attention.list', {}).then(
    (a) =>
      (liste = a.items
        .filter((i) => i.kind === 'notice')
        .map((i) => ({ code: i.reference ?? i.text, text: i.text, betrag: i.amount ?? null, anzahl: i.count ?? 1, href: i.href ?? '#/steuern', von: i.source ?? '' }))),
    (e) => ((error = e), (liste = [])),
  )
</script>

<Refusal {error} />
<!-- a fault while drawing the list shows a plain error, never an endless "Wird geladen" (#48) -->
<svelte:boundary>
  {#if liste === null}
    <p class="quiet" aria-live="polite">{t('steuern.laedt')}</p>
  {:else if !liste.length}
    <p class="quiet" data-testid="hinweise-leer">{t('hw.leer')}</p>
  {:else}
    <h2 class="list-head"><span>{t('steuern.hinweise')}</span></h2>
    <ul class="rows hinweise" data-testid="hinweise">
      {#each liste as h}
        <li data-hinweis={h.code}>
          <span>
            <a class="strong" href={h.href}>{h.text}</a>
            <br /><span class="small quiet">{t('hw.quelle')}: {h.von}{#if h.anzahl > 1}{' · '}{t('hw.mehrere', { n: h.anzahl })}{/if}</span>
          </span>
          <span class="num">{h.betrag === null ? '' : geld(h.betrag)}</span>
          <a class="btn" href={h.href}>{t('frist.oeffnen')}</a>
        </li>
      {/each}
    </ul>
    <p class="small quiet">{t('hw.foot')}</p>
  {/if}
  {#snippet failed(e)}<Refusal error={e} />{/snippet}
</svelte:boundary>

<style>
  .hinweise > li {
    display: grid;
    grid-template-columns: minmax(0, 1fr) 130px auto;
    gap: var(--s4);
    align-items: center;
    padding: var(--s3) 0;
    border-bottom: var(--hairline);
  }
  .strong {
    font-weight: var(--fw-semibold);
    text-decoration: none;
  }
  .strong:hover {
    text-decoration: underline;
  }
  @media (max-width: 760px) {
    .hinweise > li {
      grid-template-columns: minmax(0, 1fr) auto;
    }
    .hinweise > li > :first-child {
      grid-column: 1 / -1;
    }
  }
</style>
