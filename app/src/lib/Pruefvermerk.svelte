<script lang="ts">
  // The newest Prüfvermerk of a Meldung in one line: who, Beruf (self-declared), scope, comment,
  // and whether it covers the values shown (D-282). Nothing when there is none: it is voluntary.
  import { query, type Schemas } from './api'
  import { t, datum } from './i18n.svelte'
  import { tip } from './tip'

  let { meldung }: { meldung: string } = $props()
  let pv = $state<Schemas['Pruefvermerk'] | null>(null)
  $effect(() => {
    query('pruefvermerk.liste', { meldung }).then((l) => (pv = l[0] ?? null), () => (pv = null))
  })
</script>

{#if pv}
  <p class="pv" data-testid="pruefvermerk">
    <span class="status" class:an={pv.gilt_fuer_stand} class:attn={!pv.gilt_fuer_stand}><span use:tip={t('pv.tip')}>{t('pv.von', { name: pv.name, datum: datum(pv.erstellt_am) })}</span></span>
    <span class="quiet small">{[pv.beruf && t(`beruf.${pv.beruf}`), t('beruf.selbst'), t(`pv.umfang.${pv.umfang}`)].filter(Boolean).join(' · ')} · <span use:tip={t(pv.gilt_fuer_stand ? 'pv.jetzt.tip' : 'pv.alt.tip')}>{t(pv.gilt_fuer_stand ? 'pv.jetzt' : 'pv.alt')}</span></span>
    {#if pv.kommentar}<span class="quiet small">„{pv.kommentar}“</span>{/if}
  </p>
{/if}

<style>
  .pv {
    display: flex;
    flex-wrap: wrap;
    align-items: baseline;
    gap: var(--s1) var(--s3);
  }
</style>
