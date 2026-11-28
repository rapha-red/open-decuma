<script lang="ts">
  // The page of the search (`#/suche/<text>`): the same component as the overlay of the top line
  // (#238), live while typing, five hits per kind, then "Alle n anzeigen".
  import { t } from '../lib/i18n.svelte'
  import { seg } from '../lib/router.svelte'
  import Crumbs from '../lib/Crumbs.svelte'
  import Suchliste from '../lib/Suchliste.svelte'

  const s = $derived(seg())
  const frage = $derived(decodeURIComponent(s[1] ?? '').trim())
</script>

<section class="page">
  <Crumbs trail={[[t('nav.startseite'), '#/startseite']]} current={t('su.title')} />
  <div class="page-head"><h1>{t('su.title')}</h1></div>
  <div class="eng"><Suchliste q={frage} /></div>
</section>

<style>
  .eng {
    max-width: 720px;
  }
</style>
