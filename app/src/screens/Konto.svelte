<script lang="ts">
  // Konto with its groups as tabs (routes, D-426 (10)): Unternehmen (or Privat) with the section
  // Team und Zugriffe (#/konto/team scrolls to it), Automatisierung with the Schnittstellen, the tabs of
  // an extension, Du. A team member without "Verwalten" sees Du only; with it, Team stays the Inhaber's.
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
  const aktiv = $derived(s[1] === 'team' ? 'unternehmen' : s[1])
  const extra = $derived(app.seiten.filter((p) => p.ort === 'konto' && p.pfad.startsWith('konto/')))
  const tabs = $derived([
    ...(verwaltet()
      ? [
          ['unternehmen', privat ? t('konto.tab.privat') : t('konto.tab.unternehmen'), privat ? t('konto.tab.privat.tip') : t('konto.tab.unternehmen.tip')],
          ['automatisierung', t('konto.tab.automatisierung'), t('konto.tab.automatisierung.tip')],
          // Tabs of an extension (a hosted build's Tarif): the Inhaber's, like Team.
          ...(inhaber() ? extra.map((p) => [p.pfad.split('/')[1], p.titel[lang()], p.tip?.[lang()] ?? '']) : []),
        ]
      : []),
    ['du', t('konto.tab.du'), t('konto.tab.du.tip')],
  ])
  const istExtra = $derived(extra.some((p) => p.pfad === 'konto/' + s[1]))
  const gesperrt = $derived((!verwaltet() && s[1] !== 'du') || (!inhaber() && istExtra))
  // #/konto/team: the section at the top, also while the card above it and the table still load
  let seite = $state<HTMLElement>()
  $effect(() => {
    if (s[1] !== 'team' || s[2] || !seite) return
    const ro = new ResizeObserver(() => document.getElementById('konto-team')?.scrollIntoView({ block: 'start' }))
    ro.observe(seite)
    // ponytail: follows the loading for 1.5 s, then the page is the reader's
    const fertig = setTimeout(() => ro.disconnect(), 1500)
    return () => (clearTimeout(fertig), ro.disconnect())
  })
</script>

<section class="page" bind:this={seite}>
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
  {:else if s[1] === 'unternehmen' || s[1] === 'team'}
    <Unternehmen {info} {error} {neu} />
    <!-- The team stays with the Inhaber (R11); a deep link of someone else says so. -->
    {#if app.mandant && (inhaber() || s[1] === 'team')}
      <section id="konto-team" class="team" aria-labelledby="konto-team-h">
        <h2 id="konto-team-h" class="section-title" use:tip={t('konto.tab.team.tip')}>{t('konto.tab.team')}</h2>
        {#if inhaber()}<Team />{:else}<p class="note">{t('team.nur_inhaber')}</p>{/if}
      </section>
    {/if}
  {:else if s[1] === 'automatisierung'}
    <Automatisierung />
  {:else if s[1] === 'du'}
    <Du />
  {:else if istExtra}
    <ErweiterungSeite />
  {/if}
</section>

<style>
  .team {
    margin-top: var(--s6);
    padding-top: var(--s5);
    border-top: var(--hairline);
    scroll-margin-top: var(--s4);
  }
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
