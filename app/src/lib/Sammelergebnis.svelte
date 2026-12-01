<script lang="ts">
  // What a batch did: how many ran, and every item that did not with its reason.
  import { t } from './i18n.svelte'
  import { weiter, type Ergebnis } from './sammeln'

  let { e, zu, neu }: { e: Ergebnis; zu: () => void; neu: (e: Ergebnis) => void } = $props()
  let laeuft = $state(false)
  const offen = $derived(e.offen.reduce((n, t) => n + t.posten.length, 0))
  async function nochmal() {
    laeuft = true
    const r = await weiter(e)
    laeuft = false
    neu(r)
  }
</script>

<section class="ergebnis" role="status" aria-label={t('sammel.ergebnis')}>
  <p><strong>{t('sammel.n_von_m', { n: e.ok, m: e.von })}</strong>{#if e.fragen} {t('sammel.fragen', { n: e.fragen })}{/if} <span class="quiet">{t('sammel.einzeln')}</span></p>
  {#if e.hinweise.length}<ul class="quiet">{#each e.hinweise as h}<li>{t('sammel.hinweis', { n: h.n, text: h.text })}</li>{/each}</ul>{/if}
  {#if e.nicht.length}
    <h2 class="klein">{t('sammel.nicht', { n: e.nicht.length })}</h2>
    <ul class="nicht">{#each e.nicht as x}<li><a href={x.href}>{x.name}</a> <span class="quiet">{x.grund}</span></li>{/each}</ul>
  {/if}
  {#if offen}
    <p>{t('sammel.offen', { n: offen })}</p>
    <button type="button" class="btn primary" disabled={laeuft} onclick={nochmal}>{t('sammel.nochmal')}</button>
  {/if}
  <button type="button" class="btn" onclick={zu}>{t('sammel.zu')}</button>
</section>

<style>
  .ergebnis {
    padding: var(--s3) var(--s4);
    margin-bottom: var(--s4);
    border: 1px solid var(--line);
    border-radius: var(--r);
  }
  .klein {
    font-size: inherit;
    margin: var(--s3) 0 var(--s1);
  }
  .nicht {
    list-style: none;
    padding: 0;
    margin: 0 0 var(--s3);
    max-height: 18rem;
    overflow-y: auto;
  }
  .nicht li {
    padding: var(--s2) 0;
    border-bottom: 1px solid var(--line);
  }
</style>
