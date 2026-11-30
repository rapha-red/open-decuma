<script lang="ts">
  // Konto with its groups as tabs (routes): Unternehmen (or Privat), Team, Automatisierung,
  // API & Agenten (its route stays below Automatisierung), Du.
  // A team member without "Verwalten" sees Du only; with it, Team stays the Inhaber's.
  import { reiter } from '../lib/reiter'
  import { app, verwaltet, inhaber, infoLaden } from '../lib/app.svelte'
  import { t } from '../lib/i18n.svelte'
  import { gruppe, type MandantInfo } from '../lib/mandant'
  import { seg } from '../lib/router.svelte'
  import { tip } from '../lib/tip'
  import Unternehmen from './Unternehmen.svelte'
  import Team from './Team.svelte'
  import Automatisierung from './Automatisierung.svelte'
  import Du from './Du.svelte'
  import ErweiterungSeite from '../lib/ErweiterungSeite.svelte'
  import { lang } from '../lib/i18n.svelte'

  const s = $derived(seg())
  let info = $state<MandantInfo | null>(null)
  let error = $state<unknown>(null)
  // also the shell's copy: a Betrieb added here brings the Betrieb selector
  const neu = () => app.mandant && infoLaden().then((i) => (info = i), (e) => (error = e))
  neu()
  const privat = $derived(info ? gruppe(info) === 'privat' : false)
  const API = 'automatisierung/schnittstellen'
  const aktiv = $derived(s[1] === 'automatisierung' && s[2] === 'schnittstellen' ? API : s[1])
  const extra = $derived(app.seiten.filter((p) => p.ort === 'konto' && p.pfad.startsWith('konto/')))
  const tabs = $derived([
    ...(verwaltet()
      ? [
          ['unternehmen', privat ? t('konto.tab.privat') : t('konto.tab.unternehmen'), privat ? t('konto.tab.privat.tip') : t('konto.tab.unternehmen.tip')],
          // The team stays with the Inhaber (R11).
          ...(inhaber() ? [['team', t('konto.tab.team'), t('konto.tab.team.tip')]] : []),
          ['automatisierung', t('konto.tab.automatisierung'), t('konto.tab.automatisierung.tip')],
          [API, t('konto.tab.api'), t('konto.tab.api.tip')],
          // Tabs of an extension (a hosted build's Tarif): the Inhaber's, like Team.
          ...(inhaber() ? extra.map((p) => [p.pfad.split('/')[1], p.titel[lang()], p.tip?.[lang()] ?? '']) : []),
        ]
      : []),
    ['du', t('konto.tab.du'), t('konto.tab.du.tip')],
  ])
  const istExtra = $derived(extra.some((p) => p.pfad === 'konto/' + s[1]))
  const gesperrt = $derived((!verwaltet() && s[1] !== 'du') || (!inhaber() && (s[1] === 'team' || istExtra)))
</script>

<section class="page">
  <div class="page-head">
    <h1>{t('konto.titel')}</h1>
    <p class="quiet">{[app.mandant?.display_name, app.account?.display_name].filter(Boolean).join(' · ')}</p>
  </div>
  <nav class="tabs gruppen" use:reiter aria-label={t('konto.titel')}>
    {#each tabs as [k, label, hint] (k)}
      <a href={`#/konto/${k}`} aria-current={aktiv === k ? 'page' : undefined} use:tip={hint}>{label}</a>
    {/each}
  </nav>
  {#if gesperrt}
    <p class="note">{t(verwaltet() ? 'team.nur_inhaber' : 'team.kein_verwalten')}</p>
  {:else if s[1] === 'unternehmen'}
    <Unternehmen {info} {error} {neu} />
  {:else if s[1] === 'team'}
    <Team />
  {:else if s[1] === 'automatisierung'}
    <Automatisierung />
  {:else if s[1] === 'du'}
    <Du />
  {:else if istExtra}
    <ErweiterungSeite />
  {/if}
</section>

<style>
  /* the groups fit a phone without scrolling: tighter gaps, the smaller size (prototype Konto) */
  @media (max-width: 760px) {
    .gruppen {
      justify-content: space-between;
      gap: 0;
    }
    .gruppen a {
      padding: 0 var(--s1);
      font-size: var(--fs-sm);
    }
  }
</style>
