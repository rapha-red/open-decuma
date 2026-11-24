<script lang="ts">
  // Hinweise of the Einkommensteuererklärung: title, one plain line and the effect in euro; norm
  // and source open one step below ("Woher?"). A Hinweis decides nothing: "Übernehmen" writes its
  // proposal, "Nicht relevant" sets it aside and can be taken back.
  import { command } from './api'
  import { t } from './i18n.svelte'
  import { est, tun, eur, ohneNorm, KB, JAHR, type Erklaerung, type KbDok } from './est.svelte'
  import Quelle from './Quelle.svelte'

  let { e, detail = false }: { e: Erklaerung; detail?: boolean } = $props()
  type H = Erklaerung['hinweise'][number]
  const offen = $derived(e.hinweise.filter((h) => h.zustand === 'offen'))
  const beiseite = $derived(e.hinweise.filter((h) => h.zustand === 'beiseite'))
  /** The knowledge-base document a rule Hinweis rests on, by its code. */
  const QUELLE: [string, KbDok][] = [['vergleich', 'zv'], ['wirkt_sich_nicht_aus_werbungskosten', 'n'], ['wirkt_sich_nicht_aus', 'sa'], ['grenze_15', 'v'], ['miete', 'v'], ['gewerbesteuer', 'sg'], ['weitere', 'ueberblick'], ['pflicht', 'ueberblick']]
  const kb = (h: H) => QUELLE.find(([p]) => h.code?.startsWith(p))?.[1]
  const ziel = (h: H) => (h.id ? { id: h.id } : { code: h.code! })
</script>

<section class="block" id="hinweise">
  <h2 class="label"><span>{t('es.h.titel')}</span><span>{t('es.h.wirkung')}</span></h2>
  {#if offen.length}
    <ul class="plain hw">
      {#each offen as h (h.id ?? h.code)}
        <li data-hinweis={h.code ?? h.id}>
          <div>
            <strong>{h.titel}</strong><br /><span class="small">{detail ? h.text : ohneNorm(h.text)}</span>
            <details open={detail}><summary class="small">{t('es.h.woher')}</summary><p class="small">{h.norm}{#if kb(h)}{' · '}<Quelle kb={KB[kb(h)!]} />{/if}</p></details>
          </div>
          <span class="num"><strong>{Number(h.wirkung) > 0 ? '+' : ''}{eur(h.wirkung)}</strong></span>
          <span class="actions">
            {#if h.id && h.quelle !== 'regel'}<button type="button" class="btn" onclick={() => tun(() => command('hinweis.uebernehmen', { id: h.id! }))}>{t('es.h.ja')}</button>{/if}
            <button type="button" class="btn" onclick={() => tun(() => command('hinweis.beiseite', { jahr: JAHR, ...ziel(h) }))}>{t('es.h.nein')}</button>
          </span>
        </li>
      {/each}
    </ul>
  {:else}
    <p class="small quiet">{t('es.h.keine')}</p>
  {/if}
  {#if beiseite.length}
    <ul class="plain hw">
      {#each beiseite as h (h.id ?? h.code)}
        <li><span class="quiet">{h.titel}</span><span class="status">{t('es.h.beiseite')}</span><button type="button" class="link-btn" onclick={() => tun(() => command('hinweis.beiseite', { jahr: JAHR, ...ziel(h), zurueck: true }))}>{t('es.h.wieder')}</button></li>
      {/each}
    </ul>
  {/if}
  {#if est.error}<p class="small quiet">{t('es.h.fehler')}</p>{/if}
</section>

<style>
  .label {
    display: flex;
    justify-content: space-between;
    gap: var(--s3);
    font-size: var(--fs-md);
    margin: var(--s5) 0 var(--s2);
  }
  .plain {
    list-style: none;
    margin: 0;
    padding: 0;
  }
  .hw li {
    display: grid;
    grid-template-columns: minmax(0, 1fr) auto auto;
    gap: var(--s2) var(--s4);
    align-items: start;
    padding: var(--s3) 0;
    border-bottom: var(--hairline);
  }
  .actions {
    display: flex;
    gap: var(--s2);
  }
  details summary {
    cursor: pointer;
    width: fit-content;
  }
  @media (max-width: 760px) {
    .hw li {
      grid-template-columns: minmax(0, 1fr) auto;
    }
    .actions {
      grid-column: 1 / -1;
    }
  }
</style>
