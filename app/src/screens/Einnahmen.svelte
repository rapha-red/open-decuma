<script lang="ts">
  // The section Einnahmen: two equal ways in (write a Rechnung or upload the own one) and the tabs
  // Übersicht, Rechnungen, Angebote, Wiederkehrend, Mahnungen, Kunden, Produkte. Each tab is a route; a
  // detail or form is a sheet below its list.
  import { reiter } from '../lib/reiter'
  import { t } from '../lib/i18n.svelte'
  import { seg } from '../lib/router.svelte'
  import type { Key } from '../lib/strings'
  import Icon from '../lib/Icon.svelte'
  import Rechnungen from './Rechnungen.svelte'
  import Angebote from './Angebote.svelte'
  import Serien from './Serien.svelte'
  import Mahnungen from './Mahnungen.svelte'
  import Partner from './Partner.svelte'
  import Produkte from './Produkte.svelte'
  import Bereichsuebersicht from './Bereichsuebersicht.svelte'

  const TABS = ['uebersicht', 'rechnungen', 'angebote', 'wiederkehrend', 'mahnungen', 'kunden', 'produkte'] as const
  const s = $derived(seg())
</script>

<section class="page">
  <div class="page-head">
    <h1>{t('nav.einnahmen')}</h1>
    <div class="actions">
      <a class="btn" href="#/einnahmen/rechnungen/hochladen"><Icon name="hochladen" size={18} />{t('re.hochladen')}</a>
      <a class="btn primary" href="#/einnahmen/rechnungen/neu">{t('re.neu')}</a>
    </div>
  </div>
  <nav class="tabs" use:reiter aria-label={t('nav.einnahmen')}>
    {#each TABS as k (k)}<a href={'#/einnahmen/' + k} aria-current={s[1] === k ? 'page' : undefined}>{t(`ein.tab.${k}` as Key)}</a>{/each}
  </nav>
  {#if s[1] === 'uebersicht'}<Bereichsuebersicht seite="einnahmen" />
  {:else if s[1] === 'rechnungen'}<Rechnungen id={s[2]} />
  {:else if s[1] === 'angebote'}<Angebote id={s[2]} />
  {:else if s[1] === 'wiederkehrend'}<Serien id={s[2]} />
  {:else if s[1] === 'mahnungen'}<Mahnungen id={s[2]} />
  {:else if s[1] === 'kunden'}<Partner rolle="kunde" id={s[2]} />
  {:else if s[1] === 'produkte'}<Produkte id={s[2]} />
  {/if}
</section>
