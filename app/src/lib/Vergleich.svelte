<script lang="ts">
  // What was transmitted beside what the Buchungen give today, per Kennzahl: the Berichtigung of a
  // transmitted Meldung and the difference of one filed elsewhere. Decuma proposes nothing itself.
  import { t } from './i18n.svelte'
  import { tip } from './tip'
  import { geld } from './buch'
  import { labelVon, type Meldung } from './steuern'

  let { m }: { m: Meldung } = $props()
  const name = (schluessel: string) => {
    const k = m.kennzahlen.find((x) => x.schluessel === schluessel) ?? (m.ergebnis.schluessel === schluessel ? m.ergebnis : null)
    return k ? labelVon(k) : schluessel
  }
</script>

<div class="table vergleich">
  <table aria-label={t('meldung.vergleich')}>
    <thead>
      <tr>
        <th scope="col"><span class="term" use:tip={t('meldung.vergleich.tip')}>{t('meldung.vergleich')}</span></th>
        <th scope="col" class="betrag">{t('meldung.vergleich.uebermittelt')}</th>
        <th scope="col" class="betrag">{t('meldung.vergleich.berechnet')}</th>
      </tr>
    </thead>
    <tbody>
      {#each m.abweichungen as a (a.schluessel)}
        <tr>
          <td class="first">{name(a.schluessel)} {#if a.kennzahl}<span class="mono quiet">Kz {a.kennzahl}</span>{/if}</td>
          <td class="betrag" data-label={t('meldung.vergleich.uebermittelt')}><span class="m-lab">{t('meldung.vergleich.uebermittelt')}: </span>{geld(a.uebermittelt)}</td>
          <td class="betrag" data-label={t('meldung.vergleich.berechnet')}><span class="m-lab">{t('meldung.vergleich.berechnet')}: </span><strong>{geld(a.berechnet)}</strong></td>
        </tr>
      {/each}
    </tbody>
  </table>
</div>

<style>
  .vergleich {
    margin-bottom: var(--s5);
  }
  .m-lab {
    display: none;
  }
  @media (max-width: 760px) {
    .m-lab {
      display: inline;
    }
  }
</style>
