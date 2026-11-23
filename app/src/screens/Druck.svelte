<script lang="ts">
  // The print view of the input sheet: HTML in the app, printed by the browser; no PDF is rendered.
  import { t } from '../lib/i18n.svelte'
  import { seg } from '../lib/router.svelte'
  import { lesen, type Eingabeblatt } from '../lib/steuern'
  import Blatt from '../lib/Blatt.svelte'
  import Refusal from '../lib/Refusal.svelte'

  const id = seg()[1]
  let blatt = $state<Eingabeblatt | null>(null)
  let error = $state<unknown>(null)
  lesen<Eingabeblatt>('meldung.eingabeblatt', { meldung: id }).then((b) => (blatt = b), (e) => (error = e))
</script>

<main class="druck">
  <p class="actions left nicht-drucken"><a class="btn" href={`#/steuern/${id}/freigabe`}>{t('aktion.zurueck')}</a><button type="button" class="btn primary" onclick={() => print()}>{t('hand.drucken')}</button></p>
  <Refusal {error} />
  {#if blatt}
    <h1>{t('hand.blatt')}: {blatt.zeitraum.bezeichnung}</h1>
    {#if blatt.veraltet}<p class="note attn">{t('fr.veraltet')}</p>{/if}
    <Blatt {blatt} druck />
  {/if}
</main>

<style>
  .druck {
    max-width: 800px;
    margin: 0 auto;
    padding: var(--s6) var(--s4);
  }
  @media print {
    .nicht-drucken {
      display: none;
    }
  }
</style>
