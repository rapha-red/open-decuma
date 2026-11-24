<script lang="ts">
  // Phone: what the bottom bar does not reach, as one grouped list. The switcher sits at the top.
  import { app, wechseln, privat, setProfi, verwaltet, zaehler, kanzleiDa } from '../lib/app.svelte'
  import { t } from '../lib/i18n.svelte'
  import Icon from '../lib/Icon.svelte'
  import { siehtLohn } from '../lib/lohn'
</script>

<section class="page">
  <h1>{t('nav.mehr')}</h1>
  {#if kanzleiDa()}<ul class="rows"><li><a class="row" href="#/kanzlei"><span class="row-label"><Icon name="erledigen" size={16} /> {t('nav.kanzlei')}</span><Icon name="right" size={16} /></a></li></ul>{/if}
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
  <h2 class="list-head">{t('mehr.buecher')}</h2>
  <ul class="rows">
    {#if !privat()}<li><a class="row" href="#/eingang"><span class="row-label"><Icon name="eingang" size={16} /> {t('nav.eingang')}</span><Icon name="right" size={16} /></a></li>{/if}
    {#if !privat()}<li><a class="row" href="#/einnahmen"><span class="row-label"><Icon name="einnahmen" size={16} /> {t('nav.einnahmen')}</span><Icon name="right" size={16} /></a></li>
    <li><a class="row" href="#/ausgaben"><span class="row-label"><Icon name="ausgaben" size={16} /> {t('nav.ausgaben')}</span><Icon name="right" size={16} /></a></li>{/if}
    <li><a class="row" href="#/belege"><span class="row-label"><Icon name="belege" size={16} /> {t('nav.belege')}</span><Icon name="right" size={16} /></a></li>
    {#if !privat()}<li><a class="row" href="#/auswertungen"><span class="row-label"><Icon name="auswertungen" size={16} /> {t('nav.auswertungen')}</span><Icon name="right" size={16} /></a></li>{/if}
    {#if !privat() && siehtLohn()}<li><a class="row" href="#/lohn"><span class="row-label"><Icon name="lohn" size={16} /> {t('nav.lohn')}</span><Icon name="right" size={16} /></a></li>{/if}
  </ul>
  {#if !privat()}
    <h2 class="list-head">{t('mehr.ansicht')}</h2>
    <ul class="rows">
      <li><label class="row switch"><span class="row-label">{t('profi.label')}</span><input type="checkbox" role="switch" checked={app.profi} onchange={(e) => setProfi(e.currentTarget.checked)} /></label></li>
    </ul>
  {/if}
  <h2 class="list-head">{t('nav.konto')}</h2>
  <ul class="rows">
    <li><a class="row" href="#/benachrichtigungen"><span class="row-label"><Icon name="glocke" size={16} /> {t('nt.titel')}</span>{#if zaehler.glocke}<span class="row-value">{t('nt.n_ungelesen', { n: zaehler.glocke })}</span>{/if}<Icon name="right" size={16} /></a></li>
    {#if verwaltet()}
    <li><a class="row" href="#/konto/unternehmen"><span class="row-label">{app.mandant?.mandantenart === 'natuerliche_person' ? t('konto.tab.privat') : t('konto.tab.unternehmen')}</span><Icon name="right" size={16} /></a></li>
    <li><a class="row" href="#/konto/team"><span class="row-label">{t('konto.tab.team')}</span><Icon name="right" size={16} /></a></li>
    <li><a class="row" href="#/konto/automatisierung"><span class="row-label">{t('konto.tab.automatisierung')}</span><Icon name="right" size={16} /></a></li>
    {/if}
    <li><a class="row" href="#/konto/du"><span class="row-label">{t('konto.tab.du')}</span><Icon name="right" size={16} /></a></li>
  </ul>
</section>
