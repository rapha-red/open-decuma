<script lang="ts">
  // Konto with its groups as tabs (routes). In this block: Unternehmen (or Privat), Automatisierung, Du.
  import { query } from '../lib/api'
  import { app } from '../lib/app.svelte'
  import { t } from '../lib/i18n.svelte'
  import { gruppe, type MandantInfo } from '../lib/mandant'
  import { seg } from '../lib/router.svelte'
  import { tip } from '../lib/tip'
  import Unternehmen from './Unternehmen.svelte'
  import Schluessel from './Schluessel.svelte'
  import Regeln from './Regeln.svelte'
  import Freigaberichtlinie from './Freigaberichtlinie.svelte'
  import Du from './Du.svelte'

  const s = $derived(seg())
  let info = $state<MandantInfo | null>(null)
  let error = $state<unknown>(null)
  const neu = () => app.mandant && query('mandant.lesen', {}).then((i) => (info = i), (e) => (error = e))
  neu()
  const privat = $derived(info ? gruppe(info) === 'privat' : false)
  const tabs = $derived([
    ['unternehmen', privat ? t('konto.tab.privat') : t('konto.tab.unternehmen'), privat ? t('konto.tab.privat.tip') : t('konto.tab.unternehmen.tip')],
    ['automatisierung', t('konto.tab.automatisierung'), t('konto.tab.automatisierung.tip')],
    ['du', t('konto.tab.du'), t('konto.tab.du.tip')],
  ])
</script>

<section class="page">
  <div class="page-head">
    <h1>{t('konto.titel')}</h1>
    <p class="quiet">{[app.mandant?.anzeigename, app.account?.anzeigename].filter(Boolean).join(' · ')}</p>
  </div>
  <nav class="tabs" aria-label={t('konto.titel')}>
    {#each tabs as [k, label, hint] (k)}
      <a href={`#/konto/${k}`} aria-current={s[1] === k ? 'page' : undefined} use:tip={hint}>{label}</a>
    {/each}
  </nav>
  {#if s[1] === 'unternehmen'}
    <Unternehmen {info} {error} {neu} />
  {:else if s[1] === 'automatisierung'}
    <nav class="tabs sub" aria-label={t('konto.tab.automatisierung')}>
      {#each [['regeln', t('auto.regeln')], ['freigaberichtlinie', t('auto.richtlinie')], ['schnittstellen/schluessel', t('auto.schnittstellen')]] as [k, label] (k)}
        <a href={`#/konto/automatisierung/${k}`} aria-current={s[2] === k.split('/')[0] ? 'page' : undefined}>{label}</a>
      {/each}
    </nav>
    {#if s[2] === 'regeln'}
      <Regeln />
    {:else if s[2] === 'freigaberichtlinie'}
      <Freigaberichtlinie />
    {:else}
      <Schluessel />
    {/if}
  {:else if s[1] === 'du'}
    <Du />
  {/if}
</section>
