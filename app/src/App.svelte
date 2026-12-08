<script lang="ts">
  import { onMount } from 'svelte'
  import { MediaQuery } from 'svelte/reactivity'
  import { route, go, seg } from './lib/router.svelte'
  import { t, lang } from './lib/i18n.svelte'
  import { tip } from './lib/tip'
  import { onSessionEnded } from './lib/api'
  import ErweiterungSeite from './lib/ErweiterungSeite.svelte'
  import { seiteVon, seitenZaehlen, onboardingOffen } from './lib/app.svelte'
  import { app, installation, laden, abgemeldet, istProblem, privat, setProfi, zaehler, zaehlen, glocke, berater, alleMandanten, startseiteSeite } from './lib/app.svelte'
  import { BARE, PUBLIC, umleitung, known, vollbild } from './lib/routes'
  import Icon, { isIconName } from './lib/Icon.svelte'
  import Toast from './lib/Toast.svelte'
  import Refusal from './lib/Refusal.svelte'
  import StepUp from './lib/StepUp.svelte'
  import Auth from './screens/Auth.svelte'
  import Onboarding from './screens/Onboarding.svelte'
  import Rechtstexte from './screens/Rechtstexte.svelte'
  import Startseite from './screens/Startseite.svelte'
  import Konto from './screens/Konto.svelte'
  import Mehr from './screens/Mehr.svelte'
  import Mandantwahl from './screens/Mandantwahl.svelte'
  import Eingang from './screens/Eingang.svelte'
  import Belege from './screens/Belege.svelte'
  import Einnahmen from './screens/Einnahmen.svelte'
  import Ausgaben from './screens/Ausgaben.svelte'
  import Auswertungen from './screens/Auswertungen.svelte'
  import Steuern from './screens/Steuern.svelte'
  import Freigabe from './screens/Freigabe.svelte'
  import Druck from './screens/Druck.svelte'
  import Suche from './screens/Suche.svelte'
  import Verlauf from './screens/Verlauf.svelte'
  import Einladung from './screens/Einladung.svelte'
  import Benachrichtigungen from './screens/Benachrichtigungen.svelte'
  import PrivatEst from './screens/PrivatEst.svelte'
  import PrivatHome from './screens/PrivatHome.svelte'
  import PrivatErgebnis from './screens/PrivatErgebnis.svelte'
  import PrivatBescheid from './screens/PrivatBescheid.svelte'
  import PrivatAnlagen from './screens/PrivatAnlagen.svelte'
  import PrivatBelege from './screens/PrivatBelege.svelte'
  import EstFreigabe from './screens/EstFreigabe.svelte'
  import Lohn from './screens/Lohn.svelte'
  import LstaFreigabe from './screens/lohn/LstaFreigabe.svelte'
  import ZmFreigabe from './screens/ZmFreigabe.svelte'
  import JahrFreigabe from './screens/JahrFreigabe.svelte'
  import { jahrMeldung } from './lib/jahr'
  import { siehtLohn } from './lib/lohn'
  import Kanzlei from './screens/Kanzlei.svelte'
  import KeinMandant from './lib/KeinMandant.svelte'
  import Verbinden from './screens/Verbinden.svelte'
  import BankRueckkehr from './screens/BankRueckkehr.svelte'
  import Suchliste from './lib/Suchliste.svelte'
  import { such } from './lib/suche.svelte'

  const s = $derived(seg())
  // A public page of an extension is shown bare and needs no session.
  const oeffentlich = $derived(seiteVon(route.path)?.ort === 'oeffentlich')
  const bare = $derived(BARE.includes(s[0]) || vollbild(s) || oeffentlich)
  const offen = $derived(PUBLIC.includes(s[0]) || oeffentlich)
  // Ready while the Account loaded for this session is there: every sign-out (Abmelden, Überall
  // abmelden, a deleted Account) clears it, so the next route loads again and finds no session.
  let geladen = $state(false)
  const bereit = $derived(geladen && app.account !== null)

  /** Leads to the sign-in and back to this route afterwards. */
  function zurAnmeldung() {
    // The sign-in screens handle their own refusals. The hash, not `route`: a second refusal in
    // flight arrives before the hashchange and must not nest the sign-in into its own `zurueck`.
    const ziel = location.hash.slice(1)
    if (PUBLIC.includes(ziel.split(/[/?]/).filter(Boolean)[0]) || seiteVon(ziel.split('?')[0])?.ort === 'oeffentlich') return
    const zurueck = ziel
    abgemeldet()
    geladen = false
    go('/anmelden', { zurueck })
  }
  onSessionEnded.fn = zurAnmeldung

  // The instance unreachable for a moment (a restart, no network, a proxy's 5xx): the app says
  // so and tries again, signed in, after 3 s, 10 s, 30 s, then every minute. Any other refusal
  // is shown, not retried.
  const PAUSEN = [3000, 10_000, 30_000, 60_000]
  let versuche = 0
  let naechster: ReturnType<typeof setTimeout> | undefined
  let verbindet = $state(false)
  let ladefehler = $state<unknown>(null)
  const voruebergehend = (e: unknown) => istProblem(e) && (e.code === 'offline' || e.code === 'internal' || e.status >= 500)
  $effect(() => {
    // exempt: the bare routes (sign-in, invitation, onboarding, agent connect, bank callback), the public pages of an extension and the Konto
    if (bereit && onboardingOffen() && !BARE.includes(s[0]) && !offen && s[0] !== 'konto') go('/start')
  })
  async function start() {
    clearTimeout(naechster)
    naechster = undefined
    try {
      await laden()
      geladen = true
      ;[verbindet, ladefehler, versuche] = [false, null, 0]
    } catch (e) {
      if (istProblem(e) && e.code === 'not_authenticated') zurAnmeldung()
      else if (voruebergehend(e)) {
        verbindet = true
        naechster = setTimeout(() => !bereit && start(), PAUSEN[Math.min(versuche++, PAUSEN.length - 1)])
      } else ladefehler = e
    }
  }

  onMount(() => {
    installation()
  })
  $effect(() => {
    // A household's Belege are the expected Belege of its Erklärung, not the Belegarchiv.
    // an old route keeps its query (a deep link's `renews`, `von`)
    const ziel = umleitung(route.path)
    if (ziel && !(route.path === '/belege' && privat())) go(ziel, route.query)
  })
  // A route that needs a session loads the Account once; the public routes do not.
  $effect(() => {
    // after `installation`, which says which routes an extension makes public
    if (app.installiert && !offen && !bereit && !naechster && (!umleitung(route.path) || route.path === '/belege')) start()
  })

  /** Screens of a Mandant's books: without a Mandant they show one next step, not a refusal per query. */
  const BUCHSEITE = { eingang: 'nav.eingang', einnahmen: 'nav.einnahmen', ausgaben: 'nav.ausgaben', belege: 'nav.belege', auswertungen: 'nav.auswertungen', steuern: 'nav.steuern', lohn: 'nav.lohn' } as const
  const isActive = (h: string) => route.path === h || route.path.startsWith(h + '/')
  // A household's home is the conversation where the installation provides one: Chat, Belege, Erklärung.
  const home = $derived(privat() && startseiteSeite() ? { icon: 'chat' as const, label: startseiteSeite()!.titel[lang()] } : { icon: 'start' as const, label: t('nav.startseite') })
  const nav = $derived([
    // first for whoever works for several Mandanten (on the phone: first in Mehr)
    ...((alleMandanten() ? [['/kanzlei', 'mandanten', t('nav.kanzlei'), t('nav.kanzlei.tip')]] : []) as [string, string, string, string][]),
    ...((privat()
      ? [
          ['/startseite', home.icon, home.label, home.label],
          ['/belege', 'belege', t('nav.belege'), t('nav.belege.tip')],
          ['/privat/est/ergebnis', 'steuern', t('nav.est'), t('nav.est.tip')],
        ]
      : [
          ['/startseite', 'start', t('nav.startseite'), t('nav.startseite')],
          // the entries of an extension (`Seite.ort` `navigation`); their icon may be path data
          ...app.seiten.filter((p) => p.ort === 'navigation' && !p.unten).map((p) => ['/' + p.pfad, p.icon ?? 'right', p.titel[lang()], (p.tip ?? p.titel)[lang()]]),
          ['/eingang', 'eingang', t('nav.eingang'), t('nav.eingang.tip')],
          ['/einnahmen', 'einnahmen', t('nav.einnahmen'), t('nav.einnahmen.tip')],
          ['/ausgaben', 'ausgaben', t('nav.ausgaben'), t('nav.ausgaben.tip')],
          ['/steuern', 'steuern', t('nav.steuern'), t('nav.steuern.tip')],
          ['/belege', 'belege', t('nav.belege'), t('nav.belege.tip')],
          ['/auswertungen', 'auswertungen', t('nav.auswertungen'), t('nav.auswertungen.tip')],
          ...(siehtLohn() ? [['/lohn', 'lohn', t('nav.lohn'), t('nav.lohn.tip')]] : []),
        ]) as [string, string, string, string][]),
  ])
  // The count of open Vorgänge, renewed on every route change (a Command may have changed it).
  $effect(() => {
    void route.path
    if (bereit && app.mandant && app.info && !privat()) zaehlen()
    if (bereit && app.mandant) glocke()
    if (bereit && app.mandant) seitenZaehlen()
  })
  const unten = $derived(app.seiten.filter((p) => p.ort === 'navigation' && p.unten))
  const medium = new MediaQuery('max-width: 1100px')
  let railPref = $state(localStorage.getItem('decuma.rail') === '1')
  let peek = $state(false)
  const rail = $derived(medium.current ? !peek : railPref)
  function toggleRail() {
    if (medium.current) peek = !peek
    else {
      railPref = !railPref
      try {
        localStorage.setItem('decuma.rail', railPref ? '1' : '0')
      } catch {
        /* remembered for this page only */
      }
    }
  }
  // The search (#238): the field of the top line, the phone's icon and Ctrl/Cmd+K on every screen
  // of the shell open the overlay; a new route closes it, closing gives the focus back.
  const mac = /Mac|iPhone|iPad/.test(navigator.platform)
  function kuerzel(e: KeyboardEvent) {
    if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'k' && bereit && !bare) {
      e.preventDefault()
      such.offen = !such.offen
    }
  }
  $effect(() => {
    void route.path
    such.offen = false
  })
  $effect(() => {
    if (!such.offen) return
    const vorher = document.activeElement as HTMLElement | null
    return () => vorher?.focus?.()
  })
  let main = $state<HTMLElement>()
  $effect(() => {
    void route.path
    main?.scrollTo(0, 0)
    // the full screens (interview, Freigabe) scroll the window
    scrollTo(0, 0)
  })
</script>

{#snippet bell()}
  <a class="icon-btn bell" href="#/benachrichtigungen" aria-label={t('nt.titel') + (zaehler.glocke ? `: ${zaehler.glocke}` : '')} aria-current={isActive('/benachrichtigungen') ? 'page' : undefined} use:tip={t('nt.tip')}>
    <Icon name="glocke" />{#if zaehler.glocke}<span class="badge" aria-hidden="true">{zaehler.glocke}</span>{/if}
  </a>
{/snippet}

{#snippet wordmark()}
  <a class="wordmark" href="#/startseite">{#if rail}<img src="/icon.svg" alt="Decuma" width="20" height="20" />{:else}<img class="wm" src="/wordmark.svg" alt="Decuma" width="134" height="26" />{/if}</a>
{/snippet}

{#if bereit && !offen && app.account?.rechtstexte_offen?.length}
  <div class="bare"><Rechtstexte /></div>
{:else if bare}
  <div class="bare">
    {#if vollbild(s)}
      {#if bereit}{#key route.path}{#if s[0] === 'privat'}<PrivatEst />{:else if s[1].startsWith('est-')}<EstFreigabe id={s[1]} druck={s[3] === 'druck'} />{:else if s[1].startsWith('lsta-')}<LstaFreigabe zeitraum={s[1].slice(5)} druck={s[3] === 'druck'} />{:else if s[1].startsWith('zm-')}<ZmFreigabe meldung={s[1]} druck={s[3] === 'druck'} />{:else if jahrMeldung(s[1])}<JahrFreigabe id={s[1]} druck={s[3] === 'druck'} />{:else if s[3] === 'druck'}<Druck />{:else}<Freigabe />{/if}{/key}{/if}
    {:else if s[0] === 'start'}
      {#if bereit}<Onboarding />{/if}
    {:else if s[0] === 'verbinden'}
      {#if bereit}<Verbinden />{/if}
    {:else if s[0] === 'bank'}
      {#if bereit}<BankRueckkehr />{/if}
    {:else if oeffentlich}
      <ErweiterungSeite angemeldet={bereit} />
    {:else if s[0] === 'einladung'}
      {#key route.path + (route.query.token ?? '')}<Einladung />{/key}
    {:else}
      {#key route.path + (route.query.token ?? "")}<Auth />{/key}
    {/if}
  </div>
{:else if bereit}
  <div class="shell" class:rail>
    <nav class="side" aria-label={t('nav.label')}>
      <div class="brand">
        {@render wordmark()}
        <button type="button" class="icon-btn toggle" onclick={toggleRail} aria-expanded={!rail} aria-label={t(rail ? 'nav.aufklappen' : 'nav.einklappen')} use:tip={t(rail ? 'nav.aufklappen' : 'nav.einklappen')}><Icon name="sidebar" /></button>
      </div>
      {#if !rail}<Mandantwahl id="mandant-side" />{/if}
      <ul>
        {#each nav as [h, icon, label, hint] (h)}
          <li>
            <a href={'#' + h} aria-current={isActive(h) || (h.startsWith('/privat/') && isActive('/privat')) ? 'page' : undefined} aria-label={rail ? label : undefined} use:tip={rail ? label : hint}>
              {#if isIconName(icon)}<Icon name={icon} />{:else}<Icon d={icon} />{/if}<span class="lbl">{label}</span>
              {#if h === '/eingang' && zaehler.eingang}<span class="count" class:attn={zaehler.rueckfrage}>{zaehler.eingang}<span class="sr"> {t('nav.offen')}</span></span>{/if}
              {#if app.seitenZaehler[h.slice(1)]}<span class="count">{app.seitenZaehler[h.slice(1)]}<span class="sr"> {t('nav.offen')}</span></span>{/if}
            </a>
          </li>
        {/each}
      </ul>
      <div class="bottom">
        {#if !privat()}
          <label class="switch" use:tip={t('profi.tip')}><input type="checkbox" role="switch" aria-label={rail ? t('profi.label') : undefined} checked={app.profi} onchange={(e) => setProfi(e.currentTarget.checked)} /><span class="lbl">{t('profi.label')}</span></label>
        {/if}
        <a href="#/konto" aria-current={isActive('/konto') ? 'page' : undefined} aria-label={rail ? t('nav.konto') : undefined} use:tip={t('nav.konto.tip')}>
          <Icon name="konto" /><span class="lbl">{t('nav.konto')}</span>
        </a>
        <!-- the entries of an extension below Konto (`Seite.unten`) -->
        {#each unten as p (p.pfad)}
          {@const icon = p.icon ?? 'right'}
          <a href={'#/' + p.pfad} aria-current={isActive('/' + p.pfad) ? 'page' : undefined} aria-label={rail ? p.titel[lang()] : undefined} use:tip={(p.tip ?? p.titel)[lang()]}>
            {#if isIconName(icon)}<Icon name={icon} />{:else}<Icon d={icon} />{/if}<span class="lbl">{p.titel[lang()]}</span>
          </a>
        {/each}
      </div>
    </nav>

    <header class="mtop">
      {@render wordmark()}
      <a class="who" href="#/mehr"><span class="sr">{t('mandant.label')}: </span><span class="name">{app.mandant?.display_name ?? t('mandant.keiner')}{#if app.betrieb && app.info}<span class="sr">, {t('bt.label')}:</span><span class="betrieb">&nbsp;· {app.info.betriebe.find((b) => b.id === app.betrieb)?.name}</span>{/if}</span><Icon name="down" size={14} /></a>
      {@render bell()}
      <button type="button" class="icon-btn such-top" onclick={() => (such.offen = true)} aria-haspopup="dialog" aria-label={t('su.title')}><Icon name="suche" /></button>
    </header>

    <main class="main" bind:this={main} id="main">
      <!-- D-357: a compact search field beside the bell; it opens the overlay, also by Ctrl/Cmd+K -->
      <header class="top">
        <button type="button" class="suchknopf" onclick={() => (such.offen = true)} aria-haspopup="dialog" aria-keyshortcuts={mac ? 'Meta+K' : 'Control+K'}>
          <Icon name="suche" size={16} /><span>{t('su.knopf')}</span><kbd>{mac ? '⌘' : t('su.strg')} K</kbd>
        </button>
        {@render bell()}
      </header>
      {#if berater() && s[0] !== 'kanzlei'}
        <p class="als-team"><strong>{t('shell.als_berater', { mandant: app.meiner?.mandant_anzeigename ?? '' })}</strong> · <span use:tip={t('shell.berater.tip')}>{app.meiner?.permissions.verwalten ? t('recht.verwalten') : t('recht.buecher')}</span> · <a href="#/kanzlei">{t('shell.zur_kanzlei')}</a></p>
      {:else if app.meiner?.kind === 'teammitglied'}
        <p class="als-team"><strong>{t('shell.als_team', { mandant: app.meiner.mandant_anzeigename })}</strong> · <span use:tip={t('recht.freigabe.tip')}>{t(app.meiner.freigabe_erlaubt ? 'shell.freigabe_ja' : 'shell.freigabe_nein')}</span></p>
      {/if}
      {#key `${app.mandant?.mandant_id}/${app.betrieb}`}
        {#if !seiteVon(route.path) && !known(route.path)}
          <section class="page">
            <h1>{t('notfound.titel')}</h1>
            <p>{t('notfound.text')}</p>
            <p><a class="btn primary" href="#/startseite">{t('notfound.aktion')}</a></p>
          </section>
        {:else if !app.mandant && s[0] in BUCHSEITE}
          <section class="page">
            <div class="page-head"><h1>{t(BUCHSEITE[s[0] as keyof typeof BUCHSEITE])}</h1></div>
            <KeinMandant />
          </section>
        {:else if s[0] === 'startseite' && privat() && s[1] !== 'scannen'}<PrivatHome />
        {:else if s[0] === 'startseite'}<Startseite />
        {:else if s[0] === 'eingang'}<Eingang />
        {:else if s[0] === 'einnahmen'}<Einnahmen />
        {:else if s[0] === 'ausgaben'}<Ausgaben />
        {:else if s[0] === 'belege' && privat() && !['alle', 'ohne-buchung'].includes(s[1])}<PrivatBelege />
        {:else if s[0] === 'belege'}<Belege />
        {:else if s[0] === 'privat' && s[2] === 'anlagen'}<PrivatAnlagen />
        {:else if s[0] === 'privat' && s[2] === 'bescheid'}<PrivatBescheid />
        {:else if s[0] === 'privat'}<PrivatErgebnis />
        {:else if s[0] === 'auswertungen'}<Auswertungen />
        {:else if s[0] === 'steuern'}<Steuern />
        {:else if s[0] === 'lohn'}<Lohn />
        {:else if s[0] === 'konto'}<Konto />
        {:else if s[0] === 'mehr'}<Mehr />
        {:else if s[0] === 'suche'}{#key route.path}<Suche />{/key}
        {:else if s[0] === 'verlauf'}<Verlauf />
        {:else if s[0] === 'benachrichtigungen'}<Benachrichtigungen />
        {:else if s[0] === 'kanzlei'}<Kanzlei />
        {:else if seiteVon(route.path)?.ort === 'navigation'}<ErweiterungSeite />
        {/if}
      {/key}
    </main>

    <nav class="mbar" aria-label={t('nav.label')}>
      <a href="#/startseite" aria-current={isActive('/startseite') && !isActive('/startseite/scannen') ? 'page' : undefined}><Icon name={home.icon} /><span>{home.label}</span></a>
      {#if privat()}
        <a href="#/belege" aria-current={isActive('/belege') ? 'page' : undefined}><Icon name="belege" /><span>{t('nav.belege')}</span></a>
      {:else}
        <a href="#/eingang" aria-current={isActive('/eingang') ? 'page' : undefined}><span class="badge-wrap"><Icon name="eingang" />{#if zaehler.eingang}<span class="count" class:attn={zaehler.rueckfrage}>{zaehler.eingang}</span>{/if}</span><span>{t('nav.eingang')}</span></a>
      {/if}
      <a href="#/startseite/scannen" class="kamera" aria-current={isActive('/startseite/scannen') ? 'page' : undefined} aria-label={t('nav.kamera')}><span class="kamera-knopf"><Icon name="kamera" size={28} /></span></a>
      {#if privat()}<a href="#/privat/est/ergebnis" aria-current={isActive('/privat') ? 'page' : undefined}><Icon name="steuern" /><span>{t('nav.est')}</span></a>{:else}<a href="#/steuern" aria-current={isActive('/steuern') ? 'page' : undefined}><Icon name="steuern" /><span>{t('nav.steuern')}</span></a>{/if}
      <a href="#/mehr" aria-current={isActive('/mehr') || isActive('/kanzlei') || isActive('/konto') || unten.some((p) => isActive('/' + p.pfad)) || isActive('/einnahmen') || isActive('/ausgaben') || isActive('/belege') || isActive('/auswertungen') || isActive('/lohn') ? 'page' : undefined}><Icon name="mehr" /><span>{t('nav.mehr')}</span></a>
    </nav>
  </div>
{:else if verbindet || ladefehler}
  <main class="bare">{#if ladefehler}<Refusal error={ladefehler} />{:else}<p role="status">{t('verbindung.wiederherstellen')}</p>{/if}</main>
{/if}

{#if such.offen}
  <div class="such-overlay" role="presentation" onpointerdown={(e) => e.target === e.currentTarget && (such.offen = false)}>
    <div class="such-dialog" role="dialog" aria-modal="true" aria-label={t('su.title')}><Suchliste overlay /></div>
  </div>
{/if}

<svelte:window onkeydown={kuerzel} />
<Toast />
<StepUp />
