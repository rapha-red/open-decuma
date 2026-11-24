<script lang="ts">
  // The tabs of Ausgaben: the Zahlungen (Bankumsätze in and out, taken over from the Eingang) and
  // the Lieferanten.
  import { t } from './i18n.svelte'
  import { route } from './router.svelte'
  import { tip } from './tip'
  const lieferanten = $derived(route.path.startsWith('/ausgaben/lieferanten'))
</script>

<nav class="tabs" aria-label={t('nav.ausgaben')}>
  <a href="#/ausgaben/zahlungen" aria-current={lieferanten ? undefined : 'page'} use:tip={t('zahlungen.tip')}>{t('zahlungen.titel')}</a>
  <a href="#/ausgaben/lieferanten" aria-current={lieferanten ? 'page' : undefined}>{t('aus.tab.lieferanten')}</a>
</nav>
