<script lang="ts">
  // Kanzlei (D-282): a list and nothing more. The Mandanten where the person holds a Zugriff, per
  // Mandant what waits (open Rückfragen, Meldungen without a Prüfvermerk, the next Frist) and
  // "Öffnen". It owns no data and does nothing across Mandanten.
  import { app, kanzleiLaden, wechseln } from '../lib/app.svelte'
  import { t, datum } from '../lib/i18n.svelte'
  import { go } from '../lib/router.svelte'
  import { tip } from '../lib/tip'
  import type { Key } from '../lib/strings'

  kanzleiLaden()
  type Z = (typeof app.kanzlei)[number]
  const zahl = (n: number, k: 'kan.fragen' | 'kan.ohne') => (n === 1 ? t(`${k}.1` as Key) : t(k, { n }))
  function oeffnen(z: Z) {
    wechseln(z.mandant_id)
    go(z.naechste_frist ? `/steuern/${z.naechste_frist.meldung}` : '/startseite')
  }
  const beruf = $derived(app.kanzlei.find((z) => z.beruf)?.beruf)
</script>

<section class="page kanzlei">
  <div class="page-head">
    <h1><span class="term" use:tip={t('kan.tip')}>{t('kan.titel')}</span></h1>
    <p class="quiet">{[app.account?.anzeigename ?? app.account?.email, beruf && t(`beruf.${beruf}` as Key), beruf && t('beruf.selbst')].filter(Boolean).join(' · ')}</p>
  </div>
  {#if app.kanzlei.length}
    <ul class="rows">
      {#each app.kanzlei as z (z.mandant_id)}
        <li class="zeile">
          <span><strong>{z.anzeigename}</strong><br /><span class="quiet small">{t('kan.seit', { datum: datum(z.zugriff_seit) })}</span></span>
          <span><span class="status" class:attn={z.rueckfragen_offen > 0 || z.meldungen_ohne_pruefvermerk > 0}>{zahl(z.rueckfragen_offen, 'kan.fragen')}</span><br /><span class="small">{zahl(z.meldungen_ohne_pruefvermerk, 'kan.ohne')}</span></span>
          <span class="small">{#if z.naechste_frist}{t('kan.frist')}: {datum(z.naechste_frist.abgabe_bis)} · {z.naechste_frist.bezeichnung}{:else}{t('kan.keine_frist')}{/if}</span>
          <button type="button" class="btn" onclick={() => oeffnen(z)}>{t('kan.oeffnen')}<span class="sr"> {z.anzeigename}</span></button>
        </li>
      {/each}
    </ul>
  {:else}
    <p class="note">{t('kan.leer')}</p>
  {/if}
</section>

<style>
  .kanzlei {
    max-width: 1040px;
  }
  .zeile {
    display: grid;
    grid-template-columns: minmax(0, 1fr) minmax(0, 1fr) minmax(0, 1fr) auto;
    gap: var(--s2) var(--s4);
    align-items: center;
    padding: var(--s3) 0;
    border-bottom: var(--hairline);
  }
  @media (max-width: 760px) {
    .zeile {
      grid-template-columns: minmax(0, 1fr) auto;
    }
    .zeile > :nth-child(2),
    .zeile > :nth-child(3) {
      grid-column: 1 / -1;
    }
    .zeile > :nth-child(4) {
      grid-column: 2;
      grid-row: 1;
    }
  }
</style>
