<script lang="ts">
  // Startseite with its tabs: Startseite (greeting and "Nächster Schritt"), Scannen (the one way
  // in for documents) and Zu erledigen (the queue with one-tap answers). No chat area and no
  // placeholder for it. A household (Mandant "Privat") sees its Einkommensteuererklärung (PrivatStart).
  import { query } from '../lib/api'
  import { app, privat, zaehler } from '../lib/app.svelte'
  import { t, datum } from '../lib/i18n.svelte'
  import { seg } from '../lib/router.svelte'
  import { bereitschaft, gruppe, heute, themaVon, type Bereitschaft, type MandantInfo } from '../lib/mandant'
  import Icon from '../lib/Icon.svelte'
  import Naechster from '../lib/Naechster.svelte'
  import PrivatStart from './PrivatStart.svelte'
  import Refusal from '../lib/Refusal.svelte'
  import Scannen from './Scannen.svelte'
  import Erledigen from './Erledigen.svelte'
  import Vorgang from './Vorgang.svelte'
  import { freigabeFremd, fristKey, fristTitel, fristZiel, meldungListe, meldungVon, zustandText, zustandKlasse, aktion, type Frist, type Meldungszeile, type Schritt } from '../lib/steuern'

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

  // The next three Fristen with the state of their Meldung, and the most urgent Meldung as the
  // "Nächster Schritt". A transmitted Meldung is no longer named here.
  let fristen = $state<{ f: Frist; z?: Meldungszeile }[]>([])
  let meldungSchritt = $state<Schritt | null>(null)
  if (app.mandant && !privat()) {
    const j = Number(heute().slice(0, 4))
    Promise.all([meldungListe(), ...[j - 1, j].map((jahr) => query('fristen.liste', { jahr }).then((r) => r.fristen, () => [] as Frist[]))]).then(
      ([l, ...fs]) => {
        const zeilen = l.zeilen
        meldungSchritt = l.naechster_schritt && !['keiner', 'zahlen', 'erstattung'].includes(l.naechster_schritt.code) && !freigabeFremd(l.naechster_schritt) ? l.naechster_schritt : null
        fristen = fs
          .flat()
          .map((f) => ({ f, z: zeilen.find((z) => z.meldung === meldungVon(f)) }))
          .filter(({ f, z }) => z?.zustand !== 'uebermittelt' && z?.zustand !== 'entfaellt' && (f.lage !== 'abgelaufen' || z))
          .sort((a, b) => a.f.abgabe_bis.localeCompare(b.f.abgabe_bis))
          .slice(0, 3)
      },
      () => {},
    )
  }
  const ziel = (h: string | null | undefined) => (h ? (h.startsWith('#') ? h : '#' + h) : undefined)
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
    <div class="page-head"><h1>{name ? t('start.gruss', { name }) : t('start.gruss.ohne')}</h1>{#if app.mandant && !privat()}<a class="btn" href="#/verlauf">{t('start.verlauf')}</a>{/if}</div>
    <Refusal {error} />
    {#if app.mandant && privat()}
      <PrivatStart />
    {:else if !app.mandant}
      <Naechster text={t('start.ohne_mandant')} action={t('mandant.anlegen')} href="#/start" />
    {:else if info && erste?.naechster_schritt}
      {#if erste.fehlend.length}
        <Naechster text={erste.naechster_schritt} action={t('naechster.eintragen')} href={`#/konto/unternehmen/${themaVon(erste.fehlend[0].feld, gruppe(info))}`} attn />
      {:else if meldungSchritt}<Naechster text={meldungSchritt.text} action={aktion(meldungSchritt) || undefined} href={ziel(meldungSchritt.href)} attn={meldungSchritt.code !== 'freigeben'} />
      {:else}<Naechster text={erste.naechster_schritt} />{/if}
    {:else if meldungSchritt}<Naechster text={meldungSchritt.text} action={aktion(meldungSchritt) || undefined} href={ziel(meldungSchritt.href)} attn={meldungSchritt.code !== 'freigeben'} />
    {/if}
    {#if app.mandant && !privat()}
      <a class="chip" href="#/startseite/erledigen">
        <Icon name="erledigen" />
        <span><strong>{t('start.tab.erledigen')}</strong><span class="quiet">{zaehler.erledigen ? t('start.erledigen.zeile', { n: zaehler.erledigen }) : t('start.erledigen.leer')}</span></span>
        {#if zaehler.erledigen}<span class="count" class:attn={zaehler.rueckfrage}>{zaehler.erledigen}</span>{/if}
      </a>
    {/if}
    {#if fristen.length}
      <section class="naechste-fristen" aria-labelledby="fristen-h">
        <h2 id="fristen-h" class="list-head"><span>{t('start.fristen')}</span><a class="link-btn" href="#/steuern/fristen">{t('start.fristen.alle')}</a></h2>
        <ul class="rows">
          {#each fristen as { f, z } (fristKey(f))}
            <li class="row frist" data-testid="start-frist">
              <span class="row-label">{#if z}<a href={`#/steuern/${z.meldung}`}>{z.bezeichnung}</a>{:else if fristZiel(f)}<a href={fristZiel(f)}>{fristTitel(f)}</a>{:else}{fristTitel(f)}{/if}</span>
              {#if meldungVon(f)}<span class="status {zustandKlasse(z?.zustand, z?.aktion.code)}">{zustandText(z?.zustand, z?.aktion.code)}</span>{:else}<span></span>{/if}
              <strong class="row-value">{datum(f.abgabe_bis)}</strong>
            </li>
          {/each}
        </ul>
      </section>
    {/if}
  {/if}
</section>

<style>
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
