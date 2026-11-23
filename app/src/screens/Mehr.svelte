<script lang="ts">
  // Phone: what the bottom bar does not reach, as one grouped list. The switcher sits at the top.
  import { app, wechseln } from '../lib/app.svelte'
  import { t } from '../lib/i18n.svelte'
  import Icon from '../lib/Icon.svelte'
</script>

<section class="page">
  <h1>{t('nav.mehr')}</h1>
  <h2 class="list-head">{t('mehr.mandanten')}</h2>
  <ul class="rows">
    {#each app.mandanten as m (m.mandant_id)}
      <li>
        <button type="button" class="row" aria-current={m.mandant_id === app.mandant?.mandant_id ? 'true' : undefined} onclick={() => wechseln(m.mandant_id)}>
          <span class="row-label">{m.anzeigename}</span>
          {#if m.mandant_id === app.mandant?.mandant_id}<span class="row-value"><Icon name="check" size={16} /> {t('mandanten.aktiv')}</span>{/if}
        </button>
      </li>
    {/each}
    <li><a class="row" href="#/konto/unternehmen/mandanten/neu"><span class="row-label"><Icon name="plus" size={16} /> {t('mandant.anlegen')}</span></a></li>
  </ul>
  <h2 class="list-head">{t('nav.konto')}</h2>
  <ul class="rows">
    <li><a class="row" href="#/konto/unternehmen"><span class="row-label">{app.mandant?.mandantenart === 'natuerliche_person' ? t('konto.tab.privat') : t('konto.tab.unternehmen')}</span><Icon name="right" size={16} /></a></li>
    <li><a class="row" href="#/konto/automatisierung"><span class="row-label">{t('konto.tab.automatisierung')}</span><Icon name="right" size={16} /></a></li>
    <li><a class="row" href="#/konto/du"><span class="row-label">{t('konto.tab.du')}</span><Icon name="right" size={16} /></a></li>
  </ul>
</section>
