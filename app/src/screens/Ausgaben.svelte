<script lang="ts">
  // The section Ausgaben: the tabs Übersicht, Eingangsrechnungen, Zahlungen, Wiederkehrend
  // (Fixkosten), Kasse and Lieferanten.
  // Upload a Beleg is the one primary action of every tab; the bank file import is next to it.
  import { t } from '../lib/i18n.svelte'
  import { seg } from '../lib/router.svelte'
  import { dorthin } from '../lib/buch'
  import AusgabenTabs from '../lib/AusgabenTabs.svelte'
  import Icon from '../lib/Icon.svelte'
  import Zahlungen from './Zahlungen.svelte'
  import Partner from './Partner.svelte'
  import Kasse from './Kasse.svelte'
  import Fixkosten from './Fixkosten.svelte'
  import Bereichsuebersicht from './Bereichsuebersicht.svelte'
  import Eingangsrechnungen from './Eingangsrechnungen.svelte'
  const s = $derived(seg())
</script>

<section class="page">
  <div class="page-head">
    <h1>{t('nav.ausgaben')}</h1>
    <div class="actions">
      <a class="btn" href={dorthin('/eingang/import')}>{t('import.titel')}</a>
      <a class="btn primary" href="#/startseite/scannen"><Icon name="hochladen" size={18} />{t('eingang.hochladen')}</a>
    </div>
  </div>
  <AusgabenTabs />
  {#if s[1] === 'uebersicht'}
    <Bereichsuebersicht seite="ausgaben" />
  {:else if s[1] === 'eingangsrechnungen'}
    <Eingangsrechnungen />
  {:else if s[1] === 'lieferanten'}
    <Partner rolle="lieferant" id={s[2]} />
  {:else if s[1] === 'kasse'}
    <Kasse />
  {:else if s[1] === 'wiederkehrend'}
    <Fixkosten />
  {:else}
    <Zahlungen />
  {/if}
</section>
