<script lang="ts">
  // Startseite: a quiet top line (the one Nächster Schritt, the next tax Frist, Zu erledigen with its
  // count), a greeting by time of day, the composer in the centre (search and commands, "+" menu, three
  // quick actions) and at most three task cards: the setup of a new company until it is done, then the
  // recurring work. Scannen and Zu erledigen are pages below it. No chat and no placeholder for one; an
  // extension's `startseite` page takes the composer's place and owns the routes under its `pfad`
  // (ADR 0063). A household (Mandant "Privat") has its own home (PrivatHome); here it only scans.
  import { query, type Schemas } from '../lib/api'
  import { app, privat, zaehler, seiteVon, startseiteSeite } from '../lib/app.svelte'
  import Skizze, { type Art } from '../lib/Skizze.svelte'
  import { route } from '../lib/router.svelte'
  import ErweiterungSeite from '../lib/ErweiterungSeite.svelte'
  import { t, lang } from '../lib/i18n.svelte'
  import { seg } from '../lib/router.svelte'
  import { bereitschaft, gruppe, themaVon, type Bereitschaft, type MandantInfo } from '../lib/mandant'
  import { tip } from '../lib/tip'
  import { bestaetigungenLaden, offenGesamt } from '../lib/startseite.svelte'
  import Befehlsfeld from '../lib/Befehlsfeld.svelte'
  import Icon from '../lib/Icon.svelte'
  import KeinMandant from '../lib/KeinMandant.svelte'
  import Refusal from '../lib/Refusal.svelte'
  import Scannen from './Scannen.svelte'
  import Erledigen from './Erledigen.svelte'
  import Vorgang from './Vorgang.svelte'
  import { freigabeFremd, fristTitel, fristZiel, aktion, type Frist, type Meldungszeile, type Schritt } from '../lib/steuern'

  const s = $derived(seg())
  let info = $state<MandantInfo | null>(null)
  let bereit = $state<Bereitschaft[]>([])
  let error = $state<unknown>(null)
  // The next step and the Fristen are shown once both queries have answered: an early all-clear would be wrong.
  let schrittDa = $state(false)
  let fristenDa = $state(false)
  if (app.mandant)
    Promise.all([query('mandant.get', {}), bereitschaft()]).then(
      ([i, b]) => ((info = i), (bereit = b), (schrittDa = true)),
      (e) => ((error = e), (schrittDa = true)),
    )
  if (app.mandant && !privat()) bestaetigungenLaden().catch(() => {})
  const erste = $derived(bereit.find((b) => !b.ready) ?? bereit[0])

  // The three most urgent Fristen with the state of their Meldung, and the most urgent Meldung as the
  // "Nächster Schritt", from attention.list (its horizon wide enough for the next three). Overdue ones
  // first (several overdue ones as one row that leads to the Fristen), then the next due. A
  // transmitted Meldung is not listed by the instance.
  let fristen = $state<{ f: Frist; z?: Meldungszeile }[]>([])
  let ueberfaellig = $state<{ f: Frist; z?: Meldungszeile }[]>([])
  let meldungSchritt = $state<Schritt | null>(null)
  let punkte = $state<Schemas['AttentionItem'][]>([])
  let meldungPunkt = $state<Schemas['AttentionItem'] | null>(null)
  if (app.mandant && !privat()) {
    query('attention.list', { horizon_days: 400 }).then(
      (a) => {
        punkte = a.items
        const mit = a.items.filter((i) => i.frist)
        const erste = mit.find((i) => i.state && i.step && !['keiner', 'zahlen', 'erstattung'].includes(i.step))
        const schritt = erste ? { code: erste.step!, text: erste.text, href: erste.href ?? null } : null
        meldungSchritt = schritt && !freigabeFremd(schritt) ? schritt : null
        meldungPunkt = erste ?? null
        const offen = mit
          .map((i) => ({ f: i.frist as Frist, z: i.state ? ({ meldung: i.reference!, state: i.state, action: { code: i.step ?? '' }, amount: i.amount, name: fristTitel(i.frist as Frist) } as unknown as Meldungszeile) : undefined }))
          .filter(({ f, z }) => f.lage !== 'abgelaufen' || z)
        ueberfaellig = offen.filter(({ f }) => f.lage === 'abgelaufen')
        const kommend = offen.filter(({ f }) => f.lage !== 'abgelaufen')
        fristen = [...(ueberfaellig.length === 1 ? ueberfaellig : []), ...kommend].slice(0, ueberfaellig.length > 1 ? 2 : 3)
        fristenDa = true
      },
      () => (fristenDa = true),
    )
  }
  const offen = $derived(offenGesamt())
  const ziel = (h: string | null | undefined) => (h ? (h.startsWith('#') ? h : '#' + h) : undefined)
  const name = $derived(app.account?.display_name?.split(' ')[0])
  const datum = (iso: string, o: Intl.DateTimeFormatOptions) => new Intl.DateTimeFormat(lang() === 'de' ? 'de-DE' : 'en-GB', o).format(new Date(iso + 'T00:00:00'))
  // the person's own clock decides the greeting
  const stunde = new Date().getHours()
  const gruss = $derived(name ? t(stunde < 11 ? 'start.gruss.morgen' : stunde < 18 ? 'start.gruss.tag' : 'start.gruss.abend', { name }) : t('start.gruss.ohne'))

  // The one Nächster Schritt: missing master data first, then the most urgent Meldung (attention.list's order:
  // what blocks a Frist before what is ready for Freigabe), then the readiness sentence.
  const schritt = $derived.by<{ text: string; href?: string; tip?: string } | null>(() => {
    if (info && erste?.next_step && erste.missing.length) return { text: erste.next_step, href: `#/konto/unternehmen/${themaVon(erste.missing[0].feld, gruppe(info))}`, tip: t('naechster.eintragen') }
    if (meldungSchritt) return { text: meldungSchritt.text, href: ziel(meldungSchritt.href), tip: aktion(meldungSchritt) || undefined }
    if (info && erste?.next_step) return { text: erste.next_step }
    return null
  })
  const frist = $derived(fristen[0])
  const fristHref = $derived(ueberfaellig.length > 1 || !frist ? '#/steuern/fristen' : frist.z ? `#/steuern/${frist.z.meldung}` : (fristZiel(frist.f) ?? '#/steuern/fristen'))

  // Task cards: the setup until bank, company data and a first invoice are there, then the recurring work.
  let bankDa = $state<boolean | null>(null)
  let rechnungDa = $state<boolean | null>(null)
  if (app.mandant && !privat()) {
    query('bank_account.list', {}).then((k) => (bankDa = k.bank_accounts.length > 0), () => (bankDa = true))
    query('invoice.list', { per_page: 1 }).then((r) => (rechnungDa = r.rows.length > 0), () => (rechnungDa = true))
  }
  type Karte = { art: Art; titel: string; zeile?: string; href: string; fertig: boolean }
  const firmaDa = $derived(!erste?.missing.length)
  const einrichtung = $derived(bankDa === false || rechnungDa === false || !firmaDa)
  const queue = (k: Schemas['AttentionKind']) => punkte.find((p) => p.kind === k)
  const karten = $derived.by<Karte[]>(() => {
    if (bankDa === null || rechnungDa === null || !schrittDa || !fristenDa) return []
    if (einrichtung)
      return [
        { art: 'bank', titel: t('start.k.bank'), href: '#/konto/automatisierung/schnittstellen/bankkonto', fertig: !!bankDa },
        { art: 'firma', titel: t('start.k.firma'), href: '#/konto/unternehmen', fertig: firmaDa },
        { art: 'rechnung', titel: t('start.k.rechnung'), href: '#/einnahmen/rechnungen/neu', fertig: !!rechnungDa },
      ]
    const m = meldungPunkt
    const belege = queue('beleg')
    const umsaetze = queue('bank_transaction')
    const zeile = (p?: Schemas['AttentionItem']) => (p ? t('start.k.offen', { n: p.count ?? 1 }) : t('start.k.erledigt'))
    return [
      m?.frist
        ? { art: 'meldung', titel: fristTitel(m.frist as Frist), zeile: t('start.k.bis', { date: datum((m.frist as Frist).due_on, { day: 'numeric', month: 'short' }) }), href: ziel(m.href) ?? '#/steuern/meldungen', fertig: false }
        : { art: 'meldung', titel: t('start.m.meldungen'), zeile: t('start.k.erledigt'), href: '#/steuern/meldungen', fertig: true },
      { art: 'belege', titel: t('start.k.belege'), zeile: zeile(belege), href: ziel(belege?.href) ?? '#/eingang', fertig: !belege },
      { art: 'umsaetze', titel: t('start.k.umsaetze'), zeile: zeile(umsaetze), href: ziel(umsaetze?.href) ?? '#/ausgaben/zahlungen', fertig: !umsaetze },
    ]
  })
</script>

{#snippet zurueck()}
  <p class="zurueck"><a href="#/startseite"><Icon name="back" size={16} />{t('nav.startseite')}</a></p>
{/snippet}

<section class="page start">
  {#if s[1] === 'scannen' && app.mandant}
    {#if !privat()}{@render zurueck()}{/if}
    <Scannen />
    {#if s[2]}{#key s[2]}<Vorgang vorgangId={s[2]} close="#/startseite/scannen" trail={[[t('start.tab.scannen'), '#/startseite/scannen']]} />{/key}{/if}
  {:else if s[1] === 'erledigen' && app.mandant}
    {@render zurueck()}
    <Erledigen />
    {#if s[2]}{#key s[2]}<Vorgang vorgangId={s[2]} close="#/startseite/erledigen" trail={[[t('start.tab.erledigen'), '#/startseite/erledigen']]} />{/key}{/if}
  {:else if s[1] && app.mandant && seiteVon(route.path)?.ort === 'startseite'}
    <ErweiterungSeite />
  {:else}
    <Refusal {error} />
    {#if !app.mandant}
      <div class="page-head"><h1>{gruss}</h1></div>
      <KeinMandant />
    {:else}
      <div class="mitte">
        {#if !privat()}
          <nav class="oben" aria-label={t('nav.startseite')}>
            {#if !schrittDa || !fristenDa}
              <p class="quiet" role="status" data-testid="start-laedt">{t('start.laedt')}</p>
            {:else}
              {#if schritt}
                <p data-testid="start-schritt"><span class="lab">{t('naechster.label')}</span>{#if schritt.href}<a href={schritt.href} use:tip={schritt.tip ? `${schritt.text} ${schritt.tip}` : schritt.text}>{schritt.text}</a>{:else}<span class="wert" use:tip={schritt.text}>{schritt.text}</span>{/if}</p>
              {/if}
              {#if frist}
                <p data-testid="start-frist">
                  <span class="lab">{#if ueberfaellig.length}<span class="attn" data-testid="start-frist-stand">{t('start.frist.ueberfaellig')}</span>{:else}{t('start.frist')}{/if}</span>
                  <a href={fristHref} use:tip={ueberfaellig.length > 1 ? undefined : (frist.z?.name ?? fristTitel(frist.f))}>{ueberfaellig.length > 1 ? t('start.fristen.ueberfaellig', { n: ueberfaellig.length }) : datum(frist.f.due_on, { day: 'numeric', month: 'long', year: 'numeric' })}</a>
                </p>
              {/if}
            {/if}
            <a class="was" href="#/startseite/erledigen" use:tip={t('start.tab.erledigen.tip')}><Icon name="erledigen" size={16} />{t('start.tab.erledigen')}{#if offen}<span class="count" class:attn={zaehler.rueckfrage}>{offen}</span>{/if}</a>
          </nav>
        {/if}
        <h1 class="gruss">{gruss}</h1>
        {#if !privat()}
          <!-- the composer slot: an extension's `startseite` page takes the composer's place (ADR 0063) -->
          {#if startseiteSeite()}<div class="slot" data-testid="start-slot"><ErweiterungSeite /></div>{:else}<Befehlsfeld />{/if}
          {#if karten.length}
            <ul class="karten" aria-label={t('start.karten')} data-testid={einrichtung ? 'karten-einrichtung' : 'karten-laufend'}>
              {#each karten as k (k.art)}
                <li>
                  <a class="karte" href={k.href}>
                    <span class="bild"><Skizze art={k.art} /></span>
                    <span class="text"><strong>{k.titel}</strong>{#if k.zeile}<span class="quiet small">{k.zeile}</span>{/if}</span>
                    <span class="kreis" class:fertig={k.fertig}>{#if k.fertig}<Icon name="check" size={14} />{/if}<span class="sr">{t(k.fertig ? 'start.k.erledigt' : 'start.k.offen.sr')}</span></span>
                  </a>
                </li>
              {/each}
            </ul>
          {/if}
        {/if}
      </div>
    {/if}
  {/if}
</section>

<style>
  .zurueck {
    margin: 0 0 var(--s3);
  }
  .zurueck a {
    display: inline-flex;
    align-items: center;
    gap: var(--s1);
    color: var(--ink-2);
    text-decoration: none;
  }
  .zurueck a:hover {
    color: var(--ink);
  }
  .mitte {
    display: grid;
    justify-items: center;
    gap: var(--s6);
    padding-bottom: var(--s7);
  }
  .mitte > :global(*) {
    width: min(100%, 800px);
  }
  .oben {
    display: flex;
    flex-wrap: wrap;
    justify-content: center;
    align-items: end;
    gap: var(--s3) var(--s6);
    margin: 0 0 clamp(var(--s4), 8vh, 88px);
    font-size: var(--fs-sm);
  }
  .oben p {
    display: grid;
    min-width: 0;
    max-width: 36ch;
    margin: 0;
  }
  .oben .lab {
    color: var(--ink-2);
    font-size: var(--fs-xs);
  }
  .oben .lab .attn {
    color: var(--attn);
    font-weight: var(--fw-semibold);
  }
  .oben p a,
  .oben .wert {
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
    font-weight: var(--fw-semibold);
    color: var(--ink);
    text-decoration: none;
  }
  .oben p a:hover {
    text-decoration: underline;
  }
  .oben .was {
    display: inline-flex;
    align-items: center;
    gap: var(--s2);
    min-height: 32px;
    color: var(--ink-2);
    text-decoration: none;
  }
  .oben .was:hover {
    color: var(--ink);
  }
  .gruss {
    margin: 0;
    text-align: center;
    font-size: clamp(1.75rem, 3.2vw, 2.25rem);
    letter-spacing: -0.01em;
  }
  .karten {
    display: grid;
    grid-template-columns: repeat(3, minmax(0, 1fr));
    gap: var(--s4);
    margin: var(--s4) 0 0;
    padding: 0;
    list-style: none;
  }
  .karte {
    display: grid;
    grid-template-columns: minmax(0, 1fr) auto;
    gap: var(--s3);
    align-items: center;
    height: 100%;
    padding: var(--s3) var(--s4) var(--s4);
    border: var(--hairline);
    border-radius: calc(var(--r) * 2);
    background: linear-gradient(180deg, var(--accent-soft) 0, var(--accent-soft) 104px, var(--bg) 104px);
    color: var(--ink);
    text-decoration: none;
    transition: border-color var(--t-fast) var(--ease), transform var(--t-fast) var(--ease);
  }
  .karte:hover {
    border-color: var(--accent);
    transform: translateY(-2px);
  }
  .bild {
    grid-column: 1 / -1;
    display: block;
    height: 96px;
  }
  .text {
    display: grid;
    min-width: 0;
  }
  .kreis {
    display: grid;
    place-items: center;
    width: 22px;
    height: 22px;
    border: 1.5px solid var(--ink-2);
    border-radius: 50%;
  }
  .kreis.fertig {
    border-color: var(--accent);
    background: var(--accent);
    color: var(--accent-ink);
  }
  @media (max-width: 760px) {
    .mitte {
      justify-items: stretch;
      gap: var(--s4);
      padding-bottom: var(--s5);
    }
    .oben {
      justify-content: flex-start;
      margin-bottom: var(--s2);
    }
    .gruss {
      text-align: left;
    }
    /* cards become rows: the drawing small on the left */
    .karten {
      grid-template-columns: minmax(0, 1fr);
      gap: var(--s2);
      margin-top: 0;
    }
    .karte {
      grid-template-columns: 72px minmax(0, 1fr) auto;
      padding: var(--s2) var(--s3);
      background: linear-gradient(90deg, var(--accent-soft) 0, var(--accent-soft) 88px, var(--bg) 88px);
    }
    .bild {
      grid-column: auto;
      height: 48px;
    }
  }
  @media (prefers-reduced-motion: reduce) {
    .karte,
    .karte:hover {
      transition: none;
      transform: none;
    }
  }
</style>
