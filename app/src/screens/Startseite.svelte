<script lang="ts">
  // Startseite with its tabs: Suche und Befehle (greeting, "Nächster Schritt" and the one field of D-155),
  // Scannen (the one way in for documents) and Zu erledigen (the queue with one-tap answers), Verlauf as a
  // quiet link at the right. No chat area and no placeholder for it. A household (Mandant "Privat") sees
  // its Einkommensteuererklärung (PrivatStart).
  import { reiter } from '../lib/reiter'
  import { query } from '../lib/api'
  import { app, privat, zaehler } from '../lib/app.svelte'
  import { t, lang } from '../lib/i18n.svelte'
  import { seg } from '../lib/router.svelte'
  import { bereitschaft, gruppe, heute, themaVon, type Bereitschaft, type MandantInfo } from '../lib/mandant'
  import { tip } from '../lib/tip'
  import { geld } from '../lib/buch'
  import { bestaetigungenLaden, offenGesamt } from '../lib/startseite.svelte'
  import Befehlsfeld from '../lib/Befehlsfeld.svelte'
  import Icon from '../lib/Icon.svelte'
  import Naechster from '../lib/Naechster.svelte'
  import KeinMandant from '../lib/KeinMandant.svelte'
  import PrivatStart from './PrivatStart.svelte'
  import Refusal from '../lib/Refusal.svelte'
  import Scannen from './Scannen.svelte'
  import Erledigen from './Erledigen.svelte'
  import Vorgang from './Vorgang.svelte'
  import { freigabeFremd, fristKey, fristTitel, fristZiel, meldungVon, fristStand, aktion, type Frist, type Meldungszeile, type Schritt } from '../lib/steuern'

  const s = $derived(seg())
  let info = $state<MandantInfo | null>(null)
  let bereit = $state<Bereitschaft[]>([])
  let error = $state<unknown>(null)
  // The next step and the Fristen are shown once both queries have answered: an early all-clear would be wrong.
  let schrittDa = $state(false)
  let fristenDa = $state(false)
  if (app.mandant)
    Promise.all([query('mandant.lesen', {}), bereitschaft()]).then(
      ([i, b]) => ((info = i), (bereit = b), (schrittDa = true)),
      (e) => ((error = e), (schrittDa = true)),
    )
  if (app.mandant && !privat()) bestaetigungenLaden().catch(() => {})
  const erste = $derived(bereit.find((b) => !b.bereit) ?? bereit[0])

  // The three most urgent Fristen with the state of their Meldung, and the most urgent Meldung as the
  // "Nächster Schritt", from attention.list (its horizon wide enough for the next three). Overdue ones
  // first (several overdue ones as one row that leads to the Fristen), then the next due. A
  // transmitted Meldung is not listed by the instance.
  let fristen = $state<{ f: Frist; z?: Meldungszeile }[]>([])
  let ueberfaellig = $state<{ f: Frist; z?: Meldungszeile }[]>([])
  let meldungSchritt = $state<Schritt | null>(null)
  if (app.mandant && !privat()) {
    query('attention.list', { horizon_days: 400 }).then(
      (a) => {
        const mit = a.items.filter((i) => i.frist)
        const erste = mit.find((i) => i.state && i.step && !['keiner', 'zahlen', 'erstattung'].includes(i.step))
        const schritt = erste ? { code: erste.step!, text: erste.text, href: erste.href ?? null } : null
        meldungSchritt = schritt && !freigabeFremd(schritt) ? schritt : null
        const offen = mit
          .map((i) => ({ f: i.frist as Frist, z: i.state ? ({ meldung: i.reference!, zustand: i.state, aktion: { code: i.step ?? '' }, betrag: i.amount, bezeichnung: fristTitel(i.frist as Frist) } as unknown as Meldungszeile) : undefined }))
          .filter(({ f, z }) => f.lage !== 'abgelaufen' || z)
        ueberfaellig = offen.filter(({ f }) => f.lage === 'abgelaufen')
        const kommend = offen.filter(({ f }) => f.lage !== 'abgelaufen')
        fristen = [...(ueberfaellig.length === 1 ? ueberfaellig : []), ...kommend].slice(0, ueberfaellig.length > 1 ? 2 : 3)
        fristenDa = true
      },
      () => (fristenDa = true),
    )
  }
  const tag = (iso: string) => new Intl.DateTimeFormat(lang() === 'de' ? 'de-DE' : 'en-GB', { weekday: 'short', day: '2-digit', month: '2-digit', year: 'numeric' }).format(new Date(iso + 'T00:00:00'))
  const offen = $derived(offenGesamt())
  const ziel = (h: string | null | undefined) => (h ? (h.startsWith('#') ? h : '#' + h) : undefined)
  const name = $derived(app.account?.anzeigename?.split(' ')[0])
</script>

<section class="page start">
  {#if app.mandant}
    <nav class="tabs" use:reiter aria-label={t('nav.startseite')}>
      <a href="#/startseite" aria-current={!s[1] ? 'page' : undefined}><Icon name={privat() ? 'start' : 'suche'} size={16} />{t(privat() ? 'nav.startseite' : 'start.tab.suche')}</a>
      <a href="#/startseite/scannen" aria-current={s[1] === 'scannen' ? 'page' : undefined} use:tip={t('start.tab.scannen.tip')}><Icon name="kamera" size={16} />{t('start.tab.scannen')}</a>
      {#if !privat()}
        <a href="#/startseite/erledigen" aria-current={s[1] === 'erledigen' ? 'page' : undefined} use:tip={t('start.tab.erledigen.tip')}><Icon name="erledigen" size={16} />{t('start.tab.erledigen')}{#if offen}<span class="count" class:attn={zaehler.rueckfrage}>{offen}</span>{/if}</a>
        <a class="leise" href="#/verlauf" use:tip={t('start.verlauf.tip')}>{t('start.verlauf')}</a>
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
    <div class="page-head"><h1>{name ? t('start.gruss', { name }) : t('start.gruss.ohne')}</h1></div>
    <Refusal {error} />
    {#if app.mandant && privat()}
      <PrivatStart />
    {:else if !app.mandant}
      <KeinMandant />
    {:else if !schrittDa || !fristenDa}
      <p class="quiet laedt" role="status" data-testid="start-laedt">{t('start.laedt')}</p>
    {:else if info && erste?.naechster_schritt}
      {#if erste.fehlend.length}
        <Naechster text={erste.naechster_schritt} action={t('naechster.eintragen')} href={`#/konto/unternehmen/${themaVon(erste.fehlend[0].feld, gruppe(info))}`} attn />
      {:else if meldungSchritt}<Naechster text={meldungSchritt.text} action={aktion(meldungSchritt) || undefined} href={ziel(meldungSchritt.href)} attn={meldungSchritt.code !== 'freigeben'} />
      {:else}<Naechster text={erste.naechster_schritt} />{/if}
    {:else if meldungSchritt}<Naechster text={meldungSchritt.text} action={aktion(meldungSchritt) || undefined} href={ziel(meldungSchritt.href)} attn={meldungSchritt.code !== 'freigeben'} />
    {/if}
    {#if app.mandant && !privat()}
      <Befehlsfeld />
      <a class="chip" href="#/startseite/erledigen">
        <Icon name="erledigen" />
        <span><strong>{t('start.tab.erledigen')}</strong><span class="quiet">{offen ? t('start.erledigen.zeile', { n: offen }) : t('start.erledigen.leer')}</span></span>
        {#if offen}<span class="count" class:attn={zaehler.rueckfrage}>{offen}</span>{/if}
      </a>
      {#if !fristenDa || fristen.length || ueberfaellig.length}
      <section class="naechste-fristen" aria-labelledby="fristen-h">
        <h2 id="fristen-h" class="list-head"><span>{t('start.fristen')}</span><a class="link-btn" href="#/steuern/fristen">{t('start.fristen.alle')}</a></h2>
        {#if !fristenDa}
          <p class="quiet" role="status">{t('start.fristen.laedt')}</p>
        {:else}
          <ul class="rows">
            {#if ueberfaellig.length > 1}
              <li class="row frist" data-testid="start-frist">
                <span class="row-label"><a href="#/steuern/fristen">{t('start.fristen.ueberfaellig', { n: ueberfaellig.length })}</a></span>
                <span class="status attn" data-testid="start-frist-stand">{t('frist.ueberfaellig.kurz')}</span>
                <span class="row-value"><span class="quiet">{t('start.fristen.seit')}</span>&nbsp;<strong>{tag(ueberfaellig[0].f.abgabe_bis)}</strong></span>
              </li>
            {/if}
            {#each fristen as { f, z } (fristKey(f))}
              <li class="row frist" data-testid="start-frist">
                <span class="row-label">{#if z}<a href={`#/steuern/${z.meldung}`}>{z.bezeichnung}</a>{:else if fristZiel(f)}<a href={fristZiel(f)}>{fristTitel(f)}</a>{:else}{fristTitel(f)}{/if}</span>
                {#if meldungVon(f)}{@const st = fristStand(f, z)}<span class="status {st.klasse}" data-testid="start-frist-stand">{st.text}</span>{:else}<span></span>{/if}
                <span class="row-value"><strong>{tag(f.abgabe_bis)}</strong>{#if z?.betrag != null && Number(z.betrag) !== 0}<span class="quiet">&nbsp;·&nbsp;{geld(z.betrag)}</span>{/if}</span>
              </li>
            {/each}
          </ul>
        {/if}
      </section>
      {/if}
    {/if}
  {/if}
</section>

<style>
  .leise {
    margin-left: auto;
    font-weight: var(--fw-regular);
  }
  @media (max-width: 760px) {
    /* the bottom bar and Mehr reach Verlauf; the three tabs and the count must fit */
    .leise {
      display: none;
    }
    .tabs {
      gap: var(--s4);
    }
    .tabs :global(svg) {
      display: none;
    }
  }
  .laedt {
    margin: var(--s4) 0;
  }
  .naechste-fristen {
    margin-top: var(--s5);
  }
  .naechste-fristen h2 {
    display: flex;
    justify-content: space-between;
    gap: var(--s3);
  }
  .frist {
    display: grid;
    grid-template-columns: minmax(0, 1fr) auto auto;
    gap: var(--s1) var(--s4);
    align-items: center;
  }
  @media (max-width: 760px) {
    .frist {
      grid-template-columns: minmax(0, 1fr) auto;
    }
    .frist .status {
      grid-row: 2;
    }
  }
</style>
