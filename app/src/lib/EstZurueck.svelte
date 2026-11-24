<script lang="ts">
  // The estimate is withheld while an open point stands: the sentence of the instance and what to
  // answer, each with the place where it is answered.
  import { t } from './i18n.svelte'
  import { fragen, type Erklaerung } from './est.svelte'
  let { e }: { e: Erklaerung } = $props()
  const liste = $derived(fragen(e).filter((p) => p.href))
</script>

<div class="zurueck" data-testid="zurueck">
  <p class="hero">–</p>
  <p class="small">{e.einfach.satz}</p>
  {#if liste.length}
    <p class="small"><strong>{t('es.zurueck.fragen')}</strong></p>
    <ul class="small">{#each liste as p (p.code)}<li>{p.text} <a href={p.href}>{t('es.zurueck.antworten')}</a></li>{/each}</ul>
  {/if}
</div>

<style>
  .hero {
    font-size: var(--fs-xl, 1.75rem);
    margin: 0;
  }
  ul {
    margin: 0;
    padding-left: var(--s4);
    text-align: left;
  }
</style>
