<script lang="ts">
  // The section Ausgaben: the tabs Zahlungen, Wiederkehrend (Fixkosten), Lieferanten and Kasse.
  import { t } from '../lib/i18n.svelte'
  import { seg } from '../lib/router.svelte'
  import AusgabenTabs from '../lib/AusgabenTabs.svelte'
  import Zahlungen from './Zahlungen.svelte'
  import Partner from './Partner.svelte'
  import Kasse from './Kasse.svelte'
  import Fixkosten from './Fixkosten.svelte'
  const s = $derived(seg())
</script>

{#if s[1] === 'lieferanten'}
  <section class="page">
    <div class="page-head"><h1>{t('nav.ausgaben')}</h1></div>
    <AusgabenTabs />
    <Partner rolle="lieferant" id={s[2]} />
  </section>
{:else if s[1] === 'kasse'}
  <Kasse />
{:else if s[1] === 'wiederkehrend'}
  <section class="page">
    <div class="page-head"><h1>{t('nav.ausgaben')}</h1></div>
    <AusgabenTabs />
    <Fixkosten />
  </section>
{:else}
  <Zahlungen />
{/if}
