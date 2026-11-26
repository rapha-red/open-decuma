<script lang="ts">
  import Glosse from './Glosse.svelte'
  // The input sheet: the values of a released Meldungsstand in the line order of the official form,
  // as the form expects them, each with "Kopieren". On the phone every row reads in two lines. A field
  // the record does not carry (`eingeben: false`: the tax of lines 13, 14, 25, 26, lines 37, 45, 48)
  // is marked "Kontrollwert, nicht eintragen" and has no copy button.
  import { t } from './i18n.svelte'
  import { tip } from './tip'
  import { toast } from './toast.svelte'
  import { labelVon, type Eingabeblatt } from './steuern'

  let { blatt, druck = false }: { blatt: Eingabeblatt; druck?: boolean } = $props()
  async function kopieren(wert: string) {
    try {
      await navigator.clipboard.writeText(wert)
      toast(t('toast.kopiert'))
    } catch {
      /* no clipboard (an insecure context): the value stays readable to type */
    }
  }
  const hash = $derived(blatt.hash.replace(/^sha256:/, '').slice(0, 12).replace(/(.{4})(?=.)/g, '$1 '))
</script>

<dl class="kopf">
  <div><dt><Glosse text={t('hand.steuernummer')} /></dt><dd class="mono">{blatt.steuernummer}</dd></div>
  <div><dt>{t('hand.zeitraum')}</dt><dd>{blatt.zeitraum.bezeichnung}</dd></div>
  <div><dt>{t('fr.hash', { hash: '' }).trim()}</dt><dd class="mono">{hash}</dd></div>
</dl>
<ol class="blatt" data-testid="eingabeblatt">
  {#each blatt.zeilen as z (z.zeile + ':' + (z.kennzahl ?? z.label))}
    <li>
      <span class="mono kz">{z.kennzahl ? 'Kz ' + z.kennzahl : t('meldung.zeile', { n: z.zeile })}</span>
      <span class="lbl">{labelVon(z)}{#if !z.eingeben}{' '}<button type="button" class="mark term" use:tip={t('hand.kontrollwert.tip')}>{t('hand.kontrollwert')}</button>{/if}</span>
      <span class="num wert">{z.wert}</span>
      {#if !druck && z.eingeben}<button type="button" class="btn kopieren" onclick={() => kopieren(z.wert)} aria-label={t('hand.kopieren.wert', { wert: (z.kennzahl ? 'Kz ' + z.kennzahl : labelVon(z)) })}>{t('hand.kopieren')}</button>{/if}
    </li>
  {/each}
</ol>

<style>
  .kopf {
    display: flex;
    flex-wrap: wrap;
    gap: var(--s2) var(--s6);
    margin: 0 0 var(--s3);
  }
  .kopf dt {
    font-size: var(--fs-xs);
    color: var(--ink-2);
  }
  .kopf dd {
    margin: 0;
  }
  .blatt {
    list-style: none;
    margin: 0;
    padding: 0;
  }
  .blatt li {
    display: grid;
    grid-template-columns: 90px minmax(0, 1fr) auto auto;
    gap: var(--s1) var(--s4);
    align-items: center;
    min-height: 44px;
    padding: var(--s1) 0;
    border-bottom: var(--hairline);
  }
  .num {
    text-align: right;
    font-variant-numeric: tabular-nums;
    font-weight: var(--fw-semibold);
    white-space: nowrap;
  }
  @media (max-width: 760px) {
    .blatt li {
      grid-template-columns: minmax(0, 1fr) auto auto;
      padding: var(--s2) 0;
    }
    .blatt .lbl {
      grid-column: 1 / -1;
      grid-row: 2;
    }
    .blatt .kz {
      grid-row: 1;
    }
  }
  @media print {
    .blatt li {
      grid-template-columns: 90px minmax(0, 1fr) auto;
      break-inside: avoid;
    }
  }
</style>
