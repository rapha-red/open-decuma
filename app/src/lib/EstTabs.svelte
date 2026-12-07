<script lang="ts">
  // The tabs of a household's Erklärung: Ergebnis, Angaben prüfen (the interview, full screen) and Anlagen.
  import { t } from './i18n.svelte'
  import { reiter } from './reiter'
  import { seg } from './router.svelte'
  import { ERGEBNIS, pfad } from './est.svelte'

  const s = $derived(seg())
</script>

<nav class="tabs" use:reiter aria-label={t('nav.est')}>
  <a href={ERGEBNIS} aria-current={s[2] === 'ergebnis' ? 'page' : undefined}>{t('et.ergebnis')}</a>
  <a href={pfad('personen')}>{t('et.pruefen')}</a>
  <a href={pfad('anlagen')} aria-current={s[2] === 'anlagen' ? 'page' : undefined}>{t('anl.titel')}</a>
</nav>
