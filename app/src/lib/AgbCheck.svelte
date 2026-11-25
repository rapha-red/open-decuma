<script lang="ts">
  // The box at registration: the terms and the privacy notice of the installation, where it links them.
  import { app } from './app.svelte'
  import { t } from './i18n.svelte'

  let { checked = $bindable(false) }: { checked?: boolean } = $props()
  const links = $derived([app.links.agb ? 'agb' : '', app.links.datenschutz ? 'datenschutz' : ''].filter(Boolean).join('+'))
</script>

{#if links}
  <label class="check">
    <input type="checkbox" bind:checked required />
    <span>
      {#if links === 'agb+datenschutz'}
        {t('registrieren.agb.1')}<a href={app.links.agb} target="_blank" rel="noopener">{t('registrieren.agb.nutzungsbedingungen')}</a>{t('registrieren.agb.2')}<a href={app.links.datenschutz} target="_blank" rel="noopener">{t('registrieren.agb.datenschutz')}</a>{t('registrieren.agb.3')}
      {:else if links === 'agb'}
        {t('registrieren.agb.1')}<a href={app.links.agb} target="_blank" rel="noopener">{t('registrieren.agb.nutzungsbedingungen')}</a>{t('registrieren.agb.ende')}
      {:else}
        {t('registrieren.ds.1')}<a href={app.links.datenschutz} target="_blank" rel="noopener">{t('registrieren.agb.datenschutz')}</a>{t('registrieren.agb.3')}
      {/if}
    </span>
  </label>
{/if}
