<script lang="ts">
  // The tabs of Ausgaben: the Übersicht, the Eingangsrechnungen, the Zahlungen (Bankumsätze in and out, taken over from the Eingang), the
  // Fixkosten (Wiederkehrend), the Kasse (Kassenbuch), the Lieferanten.
  import { reiter } from './reiter'
  import { t } from './i18n.svelte'
  import { route } from './router.svelte'
  import { tip } from './tip'
  const lieferanten = $derived(route.path.startsWith('/ausgaben/lieferanten'))
  const kasse = $derived(route.path.startsWith('/ausgaben/kasse'))
  const fix = $derived(route.path.startsWith('/ausgaben/wiederkehrend'))
  const ueber = $derived(route.path.startsWith('/ausgaben/uebersicht'))
  const bills = $derived(route.path.startsWith('/ausgaben/eingangsrechnungen'))
</script>

<nav class="tabs" use:reiter aria-label={t('nav.ausgaben')}>
  <a href="#/ausgaben/uebersicht" aria-current={ueber ? 'page' : undefined}>{t('tab.uebersicht')}</a>
  <a href="#/ausgaben/eingangsrechnungen" aria-current={bills ? 'page' : undefined} use:tip={t('er.tab.tip')}>{t('er.tab')}</a>
  <a href="#/ausgaben/zahlungen" aria-current={lieferanten || kasse || fix || ueber || bills ? undefined : 'page'} use:tip={t('zahlungen.tip')}>{t('zahlungen.titel')}</a>
  <a href="#/ausgaben/wiederkehrend" aria-current={fix ? 'page' : undefined} use:tip={t('fx.tab.tip')}>{t('fx.tab')}</a>
  <a href="#/ausgaben/kasse" aria-current={kasse ? 'page' : undefined} use:tip={t('kb.tab.tip')}>{t('kb.tab')}</a>
  <a href="#/ausgaben/lieferanten" aria-current={lieferanten ? 'page' : undefined}>{t('aus.tab.lieferanten')}</a>
</nav>
