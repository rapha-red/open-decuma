<script lang="ts">
  // The tabs of the Eingang: the Vorgänge and the Zahlungen (Bankumsätze in and out), which keep
  // their prototype route `#/ausgaben/zahlungen` while the sections Einnahmen and Ausgaben do not exist.
  import { t } from './i18n.svelte'
  import { route } from './router.svelte'
  import { tip } from './tip'
  const zahlungen = $derived(route.path.startsWith('/ausgaben/'))
</script>

<nav class="tabs" aria-label={t('nav.eingang')}>
  <a href="#/eingang" aria-current={zahlungen ? undefined : 'page'}>{t('eingang.tab.vorgaenge')}</a>
  <a href="#/ausgaben/zahlungen" aria-current={zahlungen ? 'page' : undefined} use:tip={t('zahlungen.tip')}>{t('zahlungen.titel')}</a>
</nav>
