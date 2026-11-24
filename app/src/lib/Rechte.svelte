<script lang="ts">
  // The rights of a Zugriff as plain switches, the same in "Zugriff erteilen" and in the detail.
  // "Sieht und bearbeitet die Bücher" is always part of a Zugriff; who gives a Freigabe is the
  // Inhaber's decision.
  import { t } from './i18n.svelte'
  import { tip } from './tip'

  type R = { verwalten: boolean; freigabe: boolean; lohn: boolean }
  // A Berater has the same switches, never the Freigabe (D-282).
  let { rechte = $bindable(), freigabeFest = false, berater = false, onchange }: { rechte: R; freigabeFest?: boolean; berater?: boolean; onchange?: (r: R) => void } = $props()
  const id = $props.id()
  const set = (k: keyof R, v: boolean) => {
    rechte = { ...rechte, [k]: v }
    onchange?.(rechte)
  }
</script>

<ul class="rows rechte">
  <li><label class="switch"><input type="checkbox" role="switch" checked disabled /><span>{t('recht.buecher')}</span></label></li>
  <li>
    <label class="switch"><input type="checkbox" role="switch" checked={rechte.verwalten} onchange={(e) => set('verwalten', e.currentTarget.checked)} aria-describedby={`${id}-v`} /><span>{t('recht.verwalten')}</span></label>
    <p class="quiet small" id={`${id}-v`}>{t('recht.verwalten.zeile')}</p>
  </li>
  {#if berater}
  <li><p class="quiet small">{t('recht.berater.keine_freigabe')}</p></li>
  {:else}
  <li>
    <label class="switch"><input type="checkbox" role="switch" checked={rechte.freigabe} disabled={freigabeFest} onchange={(e) => set('freigabe', e.currentTarget.checked)} aria-describedby={freigabeFest ? `${id}-f` : undefined} /><span use:tip={t('recht.freigabe.tip')}>{t('recht.freigabe')}</span></label>
    {#if freigabeFest}<p class="quiet small" id={`${id}-f`}>{t('recht.inhaber')}</p>{/if}
  </li>
  {/if}
  <li><label class="switch"><input type="checkbox" role="switch" checked={rechte.lohn} onchange={(e) => set('lohn', e.currentTarget.checked)} /><span use:tip={t('recht.lohn.tip')}>{t('recht.lohn')}</span></label></li>
</ul>
