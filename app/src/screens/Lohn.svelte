<script lang="ts">
  // Lohn: Beschäftigte with their master data, the Abrechnung of a month with the Lohnkonto, the
  // Zahlungen of a month, the Lohnsteuer-Anmeldungen and the reports for the SV-Meldeportal with the
  // set-up of the one lohnsteuerliche Betriebsstätte, the Jahresende (Lohnsteuerbescheinigung, Jahresmeldung), the Dokumente the runs stored. Only for a
  // person with "Sieht Lohn" (D-267); the instance refuses every payroll query to anyone else.
  import { reiter } from '../lib/reiter'
  import { t } from '../lib/i18n.svelte'
  import { route, seg } from '../lib/router.svelte'
  import { siehtLohn } from '../lib/lohn'
  import { app } from '../lib/app.svelte'
  import Beschaeftigte from './lohn/Beschaeftigte.svelte'
  import Abrechnungen from './lohn/Abrechnungen.svelte'
  import Meldungen from './lohn/Meldungen.svelte'
  import Anmeldung from './lohn/Anmeldung.svelte'
  import Zahlungen from './lohn/Zahlungen.svelte'
  import Jahresende from './lohn/Jahresende.svelte'
  import Dokumente from './lohn/Dokumente.svelte'

  const s = $derived(seg())
  const TABS = ['beschaeftigte', 'abrechnungen', 'zahlungen', 'meldungen', 'jahr', 'dokumente'] as const
  /** A tab that is no tab of Lohn says so; it is not Beschäftigte under another name. */
  const unbekannt = $derived(!!s[1] && !(TABS as readonly string[]).includes(s[1]))
  const tab = $derived((TABS as readonly string[]).includes(s[1]) ? s[1] : 'beschaeftigte')
</script>

<section class="page">
  <div class="page-head"><h1>{t('nav.lohn')}</h1></div>
  {#if app.links.nicht_angeboten?.includes('lohn')}
    <p class="note">{t('lohn.nicht_angeboten')}</p>
  {:else if !siehtLohn()}
    <p class="note">{t('lohn.kein_recht')}</p>
  {:else}
    <nav class="tabs" use:reiter aria-label={t('nav.lohn')}>
      {#each TABS as k (k)}<a href={'#/lohn/' + k} aria-current={tab === k ? 'page' : undefined}>{t(`lohn.tab.${k}`)}</a>{/each}
    </nav>
    {#if unbekannt}
      <p class="note" data-testid="lohn-unbekannt">{t('lohn.unbekannt')} <a href="#/lohn/beschaeftigte">{t('lohn.tab.beschaeftigte')}</a></p>
    {:else if tab === 'abrechnungen'}
      {#key route.query.monat}<Abrechnungen id={s[2]} />{/key}
    {:else if tab === 'meldungen' && s[2]?.startsWith('lsta-')}
      {#key s[2]}<Anmeldung zeitraum={s[2].slice(5)} />{/key}
    {:else if tab === 'zahlungen'}
      {#key route.query.monat}<Zahlungen />{/key}
    {:else if tab === 'meldungen'}
      <Meldungen id={s[2]} />
    {:else if tab === 'dokumente'}
      {#key route.query.jahr}<Dokumente />{/key}
    {:else if tab === 'jahr'}
      {#key route.query.jahr}<Jahresende id={s[2]} />{/key}
    {:else}
      <Beschaeftigte id={s[2]} />
    {/if}
  {/if}
</section>
