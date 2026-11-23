<script lang="ts">
  // Startseite with its tabs: Startseite (greeting and "Nächster Schritt"), Scannen (the one way
  // in for documents) and Zu erledigen (the queue with one-tap answers). No chat area and no
  // placeholder for it. A Mandant "Privat" sees the Einkommensteuererklärung as "kommt bald".
  import { query } from '../lib/api'
  import { app, privat, zaehler } from '../lib/app.svelte'
  import { t } from '../lib/i18n.svelte'
  import { seg } from '../lib/router.svelte'
  import { bereitschaft, gruppe, themaVon, type Bereitschaft, type MandantInfo } from '../lib/mandant'
  import Icon from '../lib/Icon.svelte'
  import Naechster from '../lib/Naechster.svelte'
  import Bald from '../lib/Bald.svelte'
  import Refusal from '../lib/Refusal.svelte'
  import Scannen from './Scannen.svelte'
  import Erledigen from './Erledigen.svelte'
  import Vorgang from './Vorgang.svelte'

  const s = $derived(seg())
  let info = $state<MandantInfo | null>(null)
  let bereit = $state<Bereitschaft[]>([])
  let error = $state<unknown>(null)
  if (app.mandant)
    Promise.all([query('mandant.lesen', {}), bereitschaft()]).then(
      ([i, b]) => ((info = i), (bereit = b)),
      (e) => (error = e),
    )
  const erste = $derived(bereit.find((b) => !b.bereit) ?? bereit[0])
  const name = $derived(app.account?.anzeigename?.split(' ')[0])
</script>

<section class="page start">
  {#if app.mandant}
    <nav class="tabs" aria-label={t('nav.startseite')}>
      <a href="#/startseite" aria-current={!s[1] ? 'page' : undefined}><Icon name="start" size={16} />{t('nav.startseite')}</a>
      <a href="#/startseite/scannen" aria-current={s[1] === 'scannen' ? 'page' : undefined}><Icon name="kamera" size={16} />{t('start.tab.scannen')}</a>
      {#if !privat()}
        <a href="#/startseite/erledigen" aria-current={s[1] === 'erledigen' ? 'page' : undefined}><Icon name="erledigen" size={16} />{t('start.tab.erledigen')}{#if zaehler.erledigen}<span class="count" class:attn={zaehler.rueckfrage}>{zaehler.erledigen}</span>{/if}</a>
      {/if}
    </nav>
  {/if}
  {#if s[1] === 'scannen' && app.mandant}
    <Scannen />
    {#if s[2]}{#key s[2]}<Vorgang vorgangId={s[2]} close="#/startseite/scannen" trail={[[t('start.tab.scannen'), '#/startseite/scannen']]} />{/key}{/if}
  {:else if s[1] === 'erledigen' && app.mandant}
    <Erledigen />
    {#if s[2]}{#key s[2]}<Vorgang vorgangId={s[2]} close="#/startseite/erledigen" trail={[[t('start.tab.erledigen'), '#/startseite/erledigen']]} />{/key}{/if}
  {:else}
    <h1>{name ? t('start.gruss', { name }) : t('start.gruss.ohne')}</h1>
    <Refusal {error} />
    {#if !app.mandant}
      <Naechster text={t('start.ohne_mandant')} action={t('mandant.anlegen')} href="#/start" />
    {:else if info && erste?.naechster_schritt}
      {#if erste.fehlend.length}
        <Naechster text={erste.naechster_schritt} action={t('naechster.eintragen')} href={`#/konto/unternehmen/${themaVon(erste.fehlend[0].feld, gruppe(info))}`} attn />
      {:else}<Naechster text={erste.naechster_schritt} />{/if}
    {/if}
    {#if app.mandant && !privat()}
      <a class="chip" href="#/startseite/erledigen">
        <Icon name="erledigen" />
        <span><strong>{t('start.tab.erledigen')}</strong><span class="quiet">{zaehler.erledigen ? t('start.erledigen.zeile', { n: zaehler.erledigen }) : t('start.erledigen.leer')}</span></span>
        {#if zaehler.erledigen}<span class="count" class:attn={zaehler.rueckfrage}>{zaehler.erledigen}</span>{/if}
      </a>
    {/if}
    {#if info && gruppe(info) === 'privat'}<Bald id="einkommensteuer" />{/if}
  {/if}
</section>
