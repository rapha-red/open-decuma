<script lang="ts">
  import Glosse from '../lib/Glosse.svelte'
  // Steuern with the tabs Fristen (a time axis of the Meldezeiträume with Frist, state and next
  // step), Meldungen (every Meldung grouped by year, filters by year and state, the most important
  // step above) and Einstellungen (sentences). Any other segment is one Meldung.
  import { reiter } from '../lib/reiter'
  import { untrack } from 'svelte'
  import { command, query, type Warnung } from '../lib/api'
  import { toast } from '../lib/toast.svelte'
  import Warnungen from '../lib/Warnungen.svelte'
  import { t, datum } from '../lib/i18n.svelte'
  import { route, seg, setQuery } from '../lib/router.svelte'
  import { tip } from '../lib/tip'
  import { geld } from '../lib/buch'
  import { heute } from '../lib/mandant'
  import type { Key } from '../lib/strings'
  import { freigabeFremd, standKey, standText, fristKey, fristTitel, fristZiel, meldungListe, meldungVon, fristStand, zustandText, zustandKlasse, aktion, type Frist, type Meldungszeile, type Schritt } from '../lib/steuern'
  import Naechster from '../lib/Naechster.svelte'
  import Icon from '../lib/Icon.svelte'
  import Klein from '../lib/Klein.svelte'
  import Refusal from '../lib/Refusal.svelte'
  import Meldung from './Meldung.svelte'
  import Zm from './Zm.svelte'
  import Extern from './Extern.svelte'
  import Einstellungen from './SteuernEinstellungen.svelte'
  import Jahresabschluss from './Jahresabschluss.svelte'
  import Jahreserklaerung from './Jahreserklaerung.svelte'
  import { jahrMeldung, sichtLesen, type Art } from '../lib/jahr'
  import { app } from '../lib/app.svelte'
  import Verwaltung from './Verwaltung.svelte'
  import Hinweise from './Hinweise.svelte'

  const TABS = ['fristen', 'meldungen', 'hinweise', 'einstellungen', 'verwaltung'] as const
  const s = $derived(seg())
  const tab = $derived(TABS.find((x) => x === s[1]))

  let zeilen = $state<Meldungszeile[]>([])
  let zuerst = $state<Schritt | null>(null)
  let fristen = $state<Frist[]>([])
  /** The years whose yearly returns wait on a fact (frist.list warning `annual_return_question`): answered in Steuern > Einstellungen. */
  let fragen = $state<number[]>([])
  let fristWarnungen = $state<Warnung[]>([])
  let error = $state<unknown>(null)
  let zeilenGeladen = $state(false)
  let fristenGeladen = $state(false)
  const jahr = Number(heute().slice(0, 4))
  let neu = $state(0)
  /** The yearly returns of this Mandant: a Kapitalgesellschaft keeps books; a natural person with an EÜR has the EÜR. */
  const jahresarten = $derived(app.info?.mandantenart === 'juristische_person' ? (['ust', 'kst', 'gewst', 'ebilanz'] as const) : app.info?.bilanz === false ? (['ust', 'euer'] as const) : (['ust', 'ebilanz'] as const))
  $effect(() => {
    void neu
    if (tab === 'einstellungen' || tab === 'verwaltung' || tab === 'hinweise' || !tab) return
    meldungListe().then((r) => ((zeilen = r.rows), (zuerst = r.next_step), (error = null), (zeilenGeladen = true)), (e) => ((error = e), (zeilenGeladen = true)))
  })
  // The yearly returns and the Jahresabschluss of the last two years, one row each with state, amount and next step;
  // a return the instance does not offer for the year (a year before the books) is left out.
  type JahrZeile = { key: string; jahr: number; href: string; titel: string; frist: string | null; zustand: string; stand: string; text: string; betrag: string | null; schritt: string; gesperrt: boolean }
  let jahresZeilen = $state<JahrZeile[]>([])
  const ja = $derived(app.info?.bilanz !== false && app.info?.mandantenart === 'juristische_person')
  $effect(() => {
    void neu
    if (tab !== 'meldungen') return
    const lesen = (j: number, a: Art) =>
      sichtLesen(a, j).then(
        (m): JahrZeile => {
          const stand = standKey(m.zustand, !m.rueckfragen.length && !m.offen.length ? 'freigeben' : undefined)
          return {
            key: `${a}-${j}`,
            jahr: j,
            href: `#/steuern/${a}-${j}`,
            titel: t(`je.titel.${a}` as Key, { jahr: j }),
            frist: m.frist,
            zustand: m.zustand,
            stand,
            text: standText(stand),
            betrag: m.abschluss,
            // the instance names the open Voranmeldungen by id; the row says how many
            schritt: m.offen.length ? t('steuern.offene_ustva', { n: m.offen.length }) : m.naechster,
            gesperrt: false,
          }
        },
        () => null,
      )
    const abschluss = (j: number) =>
      query('closing.workbook', { year: j }).then(
        (am): JahrZeile => {
          const n = am.steps.filter((x) => x.state === 'erledigt').length
          const z = am.next_step
          return { key: `ja-${j}`, jahr: j, href: `#/steuern/jahresabschluss/${j}`, titel: t('ja.titel', { jahr: j }), frist: null, zustand: n === am.steps.length ? 'uebermittelt' : n ? 'entwurf' : 'offen', stand: n === am.steps.length ? 'uebermittelt' : n ? 'entwurf' : 'offen', text: t('steuern.schritte', { n, m: am.steps.length }), betrag: null, schritt: z ? t(`ja.ns.${z}` as Key) : t('ja.ns.fertig', { jahr: j, next: j + 1 }), gesperrt: am.sperre === 'gesperrt' }
        },
        () => null,
      )
    const alle = [jahr, jahr - 1].flatMap((j) => [...(ja ? [abschluss(j)] : []), ...jahresarten.map((a) => lesen(j, a))])
    Promise.all(alle).then((r) => (jahresZeilen = r.filter((x): x is JahrZeile => !!x)))
  })
  $effect(() => {
    if (tab !== 'fristen') return
    // the coming Fristen: last year's periods whose Frist runs into this year, and this year's
    const frage = (w: Warnung) => w.code === 'annual_return_question'
    Promise.all([jahr - 1, jahr].map((j) => query('frist.list', { year: j }).catch(() => ({ year: j, fristen: [] as Frist[], warnings: [] as Warnung[] })))).then((rs) => {
      fristen = rs.flatMap((r) => r.fristen)
      fragen = rs.filter((r) => (r.warnings ?? []).some(frage)).map((r) => r.year)
      // Any other warning of both years is shown once.
      fristWarnungen = [...new Map(rs.flatMap((r) => (r.warnings ?? []).filter((w) => !frage(w))).map((w) => [w.text, w])).values()]
      fristenGeladen = true
    })
  })
  // Back from the sheet "extern abgegeben": the list shows the new state.
  $effect(() => {
    if (tab === 'meldungen' && !s[2]) untrack(() => neu++)
  })

  const zeile = (f: Frist) => zeilen.find((z) => z.meldung === meldungVon(f))
  /** tax_payment.confirm_no_bescheid (Freigabeklasse ledger_write): the hint ends for that Steuerart and year. */
  async function keinBescheid(f: Frist) {
    const [steuerart, year] = f.period.kennung.split('-')
    try {
      await command('tax_payment.confirm_no_bescheid', { steuerart, year: Number(year) })
      fristen = fristen.filter((x) => x !== f)
      toast(t('frist.vzb.bestaetigt'))
    } catch (e) {
      error = e
    }
  }
  /** Upcoming, plus what is passed and still waits on the person; the next twelve unless all are asked for. */
  const kommende = $derived(
    fristen
      // A Vorauszahlung passed and not paid stays too (#218), and so does the hint to record a
      // Vorauszahlungsbescheid (it ends only with the Bescheid or the answer that there is none).
      .filter((f) => f.tage >= 0 || ['entwurf', 'freigegeben', 'berichtigung_noetig'].includes(zeile(f)?.state ?? '') || (f.meldungsart === 'vorauszahlung' && f.lage === 'abgelaufen') || f.meldungsart === 'vorauszahlungsbescheid')
      .sort((a, b) => a.due_on.localeCompare(b.due_on)),
  )
  /** Passed and still open: the consequence of filing late is said once above the list, not on every row. */
  const verspaetet = $derived(kommende.filter((f) => f.tage < 0 && f.folge && !zeile(f)?.transferticket && zeile(f)?.state !== 'entfaellt'))
  let alleFristen = $state(false)
  const gezeigt = $derived(alleFristen ? kommende : kommende.slice(0, 12))
  /** "bereit zur Freigabe" is an Entwurf whose step is the Freigabe. */
  const stand = (z: Meldungszeile | undefined) => zustandText(z?.state, z?.action.code)
  const klasse = (z: Meldungszeile | undefined) => zustandKlasse(z?.state, z?.action.code)
  const ziel = (h: string | null | undefined) => (h ? (h.startsWith('#') ? h : '#' + h) : undefined)
  const wann = (f: Frist) => (f.tage === 0 ? t('frist.heute') : f.tage === 1 ? t('frist.morgen') : f.tage > 0 ? t('frist.in_tagen', { n: f.tage }) : t('frist.vor_tagen', { n: -f.tage }))

  // Meldungen: grouped by year, filtered in the URL.
  const fJahr = $derived(route.query['f.jahr'] ?? '')
  const fZustand = $derived(route.query['f.zustand'] ?? '')
  const jahre = $derived([...new Set([...zeilen.map((z) => z.year), ...jahresZeilen.map((z) => String(z.jahr))])].sort((a, b) => b.localeCompare(a)))
  const fArt = $derived(route.query['f.art'] ?? '')
  const fText = $derived((route.query.q ?? '').toLowerCase())
  const ARTEN = ['ustva', 'zm', 'jahr'] as const
  const passt = (art: string, titel: string) => (!fArt || art === fArt) && (!fText || titel.toLowerCase().includes(fText))
  const gefiltert = $derived(zeilen.filter((z) => (!fJahr || String(z.year) === fJahr) && (!fZustand || standKey(z.state, z.action.code) === fZustand) && passt(z.meldung.startsWith('zm-') ? 'zm' : 'ustva', z.name)))
  const filterAktiv = $derived(!!(fJahr || fZustand || fArt || fText))
  // Sorting within each year, in the URL like the filters: a column key, descending with a leading '-'.
  const sort = $derived(route.query.sort ?? '')
  const SORT: Record<string, (z: Meldungszeile) => string | number> = {
    meldung: (z) => z.von,
    frist: (z) => z.frist?.due_on ?? '',
    zustand: (z) => stand(z),
    betrag: (z) => Number(z.amount),
  }
  const sortiert = (g: Meldungszeile[]) => {
    const f = SORT[sort.replace(/^-/, '')]
    if (!f) return g
    const d = sort.startsWith('-') ? -1 : 1
    return [...g].sort((a, b) => {
      const [x, y] = [f(a), f(b)]
      return d * (typeof x === 'number' && typeof y === 'number' ? x - y : String(x).localeCompare(String(y)))
    })
  }
  const sortBy = (k: string) => setQuery({ sort: sort === k ? '-' + k : sort === '-' + k ? undefined : k })
  const ariaSort = (k: string) => (sort === k ? 'ascending' : sort === '-' + k ? 'descending' : undefined)
  const jGefiltert = $derived(jahresZeilen.filter((z) => (!fJahr || String(z.jahr) === fJahr) && (!fZustand || z.stand === fZustand) && passt('jahr', z.titel)))
  /** Per year: the yearly returns and the Jahresabschluss first, then the Voranmeldungen. */
  const gruppen = $derived(jahre.map((j) => [j, jGefiltert.filter((z) => String(z.jahr) === j), sortiert(gefiltert.filter((z) => z.year === j))] as const).filter(([, a, b]) => a.length || b.length))
  let zu = $state<Record<string, boolean>>({})
  // The Stand filter offers exactly the states the rows show ("bereit zur Freigabe" is an Entwurf
  // whose step is the Freigabe), in the order of the work; the Jahresabschluss row shows its steps,
  // not a state, so it offers none.
  const REIHE = ['offen', 'entwurf', 'bereit', 'wartet_auf_jahresabschluss', 'freigegeben', 'berichtigung_noetig', 'uebermittelt', 'entfaellt']
  const ZUSTAENDE = $derived(REIHE.filter((k) => k === fZustand || zeilen.some((z) => standKey(z.state, z.action.code) === k) || jahresZeilen.some((z) => z.stand === k && !z.key.startsWith('ja-'))))
</script>

{#snippet tabNav()}
  <nav class="tabs" use:reiter aria-label={t('nav.steuern')}>
    {#each TABS as x}<a href={`#/steuern/${x}`} aria-current={tab === x ? 'page' : undefined} use:tip={t(`steuern.${x}.tip` as Key)}>{t(`steuern.${x}` as Key)}</a>{/each}
    {#if ja}<a href="#/steuern/jahresabschluss" aria-current={s[1] === 'jahresabschluss' ? 'page' : undefined} use:tip={t('steuern.jahresabschluss.tip')}>{t('steuern.jahresabschluss')}</a>{/if}
  </nav>
{/snippet}
{#if s[1] === 'jahresabschluss'}
  {#key s[2]}<Jahresabschluss tabs={tabNav} />{/key}
{:else if !tab}
  {#key s[1]}{#if s[1].startsWith('zm-')}<Zm id={s[1]} />{:else if jahrMeldung(s[1])}<Jahreserklaerung id={s[1]} />{:else}<Meldung id={s[1]} />{/if}{/key}
{:else}
  <section class="page">
    <div class="page-head"><h1>{t('nav.steuern')}</h1></div>
    {@render tabNav()}
    <Refusal {error} />
    {#if tab === 'fristen' || tab === 'meldungen'}<Klein kurz />{/if}

    {#if tab === 'fristen'}
      {#if !(fristenGeladen && zeilenGeladen)}
        <p class="quiet" aria-live="polite" data-testid="fristen-laedt">{t('steuern.laedt')}</p>
      {:else}
      {#if fragen.length}
        <p class="note attn" data-testid="frist-fragen"><strong>{t('frist.fragen', { jahr: fragen.join(t('frist.fragen.und')) })}</strong> {t(app.info?.rechtsform === 'ev' ? 'frist.fragen.verein' : 'frist.fragen.taetigkeit')} <a href="#/steuern/einstellungen">{t('frist.fragen.zu')}</a></p>
      {/if}
      <Warnungen warnungen={fristWarnungen} />
      {#if verspaetet.length}<p class="note attn" data-testid="verspaetet">{t('frist.ueberfaellig', { n: verspaetet.length })} {verspaetet[0].folge}</p>{/if}
      <ol class="achse" aria-label={t('steuern.fristen')}>
        {#each gezeigt as f, i (fristKey(f))}
          {@const z = zeile(f)}
          <li data-testid="frist-{fristKey(f)}">
            <div class="wann"><strong>{datum(f.due_on)}</strong><span class="quiet">{wann(f)}</span></div>
            <div class="punkt {klasse(z)}" class:attn={f.lage !== 'offen' && ((z && z.state !== 'uebermittelt' && z.state !== 'entfaellt') || (!z && f.amount && f.lage !== 'erledigt') || f.meldungsart === 'vorauszahlungsbescheid')}></div>
            <div class="was">
              <div>
                {#if z}<a class="name" href={`#/steuern/${z.meldung}`}>{z.name}</a>{:else if fristZiel(f)}<a class="name" href={fristZiel(f)}>{fristTitel(f)}</a>{:else}<span class="name">{fristTitel(f)}</span>{/if}
                <p>
                  {#if meldungVon(f) || (f.amount && (f.lage === 'abgelaufen' || f.lage === 'erledigt'))}{@const st = fristStand(f, z)}<span class="status {st.klasse}">{st.text}</span>{/if}
                  {#if f.voluntary}<span class="quiet">{t('vw.kal.freiwillig')}</span>{/if}
                  {#if !z && f.amount}<span class="quiet" data-testid="frist-betrag">{meldungVon(f) || f.lage === 'abgelaufen' || f.lage === 'erledigt' ? ' · ' : ''}{t('frist.betrag')} {geld(f.amount)}</span>{/if}
                  {#if z}<span class="quiet"> · {t(f.meldungsart === 'zusammenfassende_meldung' ? 'zm.sum' : Number(z.amount) < 0 ? 'meldung.erstattung' : 'meldung.zahllast')} {geld(f.meldungsart === 'zusammenfassende_meldung' ? z.amount : String(z.amount).replace('-', ''))}</span>{/if}
                </p>
                {#if f.anlagen.length || f.conditional}<p class="quiet klein" data-testid="frist-zusatz">{[f.anlagen.length ? t('frist.anlagen', { anlagen: f.anlagen.join(', ') }) : '', f.conditional ? t('frist.bedingt') : ''].filter(Boolean).join(' · ')}</p>{/if}
                {#if f.notice && ['vorauszahlungsbescheid', 'vorauszahlung', 'steuerzahlung'].includes(f.meldungsart)}<p class="quiet klein" class:attn={f.meldungsart !== 'vorauszahlungsbescheid'} data-testid="frist-hinweis">{f.notice}</p>{/if}
                {#if f.dauerfristverlaengerung}<p class="quiet klein"><Glosse text={t('frist.dfv')} /></p>{/if}
              </div>
              {#if z && aktion(z.action) && z.action.code !== 'keiner'}
                <a class="btn" class:primary={i === 0} href={ziel(z.action.href)} use:tip={z.action.text}>{aktion(z.action)}</a>
              {:else if z}
                <a class="btn" class:primary={i === 0} href={`#/steuern/${z.meldung}`}>{t('frist.oeffnen')}</a>
              {:else if !meldungVon(f)}
                <a class="btn" class:primary={i === 0} href={fristZiel(f) ?? '#/steuern/verwaltung'}>{t('frist.oeffnen')}</a>
                {#if f.meldungsart === 'vorauszahlungsbescheid'}<button type="button" class="btn" use:tip={t('frist.vzb.keiner.tip')} onclick={() => keinBescheid(f)}>{t('frist.vzb.keiner')}</button>{/if}
              {/if}
            </div>
          </li>
        {/each}
      </ol>
      {#if kommende.length > gezeigt.length}<p><button type="button" class="btn" onclick={() => (alleFristen = true)}>{t('frist.weitere', { n: kommende.length - gezeigt.length })}</button></p>{/if}
      {/if}
    {:else if tab === 'meldungen'}
      {#if app.info?.mandantenart === 'personengesellschaft'}<p class="note"><a href={`#/steuern/feststellung-${jahr}`}>{t('je.titel.feststellung', { jahr })}</a></p>{/if}
      {#if zuerst && zuerst.code !== 'keiner' && !freigabeFremd(zuerst)}<Naechster text={zuerst.text} action={aktion(zuerst) || undefined} href={ziel(zuerst.href)} attn={zuerst.code !== 'freigeben'} />{/if}
      <div class="toolbar">
        <input class="search" type="search" aria-label={t('meldungen.suchen')} placeholder={t('tabelle.suchen.platzhalter')} value={route.query.q ?? ''} oninput={(e) => setQuery({ q: e.currentTarget.value || undefined })} />
        <label class="field inline"><span class="sr">{t('meldungen.art')}</span>
          <select value={fArt} onchange={(e) => setQuery({ 'f.art': e.currentTarget.value || undefined })}>
            <option value="">{t('meldungen.art')}: {t('tabelle.alle')}</option>
            {#each ARTEN as a (a)}<option value={a}>{t(`meldungen.art.${a}` as Key)}</option>{/each}
          </select>
        </label>
        <label class="field inline"><span class="sr">{t('meldungen.jahr')}</span>
          <select value={fJahr} onchange={(e) => setQuery({ 'f.jahr': e.currentTarget.value || undefined })}>
            <option value="">{t('meldungen.jahr')}: {t('tabelle.alle')}</option>
            {#each jahre as j}<option value={String(j)}>{j}</option>{/each}
          </select>
        </label>
        <label class="field inline"><span class="sr">{t('meldungen.zustand')}</span>
          <select value={fZustand} onchange={(e) => setQuery({ 'f.zustand': e.currentTarget.value || undefined })}>
            <option value="">{t('meldungen.zustand')}: {t('tabelle.alle')}</option>
            {#each ZUSTAENDE as z (z)}<option value={z}>{standText(z)}</option>{/each}
          </select>
        </label>
        <span class="quiet treffer" aria-live="polite">{filterAktiv ? t('tabelle.n_von_m', { n: gefiltert.length + jGefiltert.length, m: zeilen.length + jahresZeilen.length }) : t('tabelle.n', { n: zeilen.length + jahresZeilen.length })}</span>
      </div>
      {#snippet kopf(k: string, label: string, num = false, tipText?: string)}
        <th scope="col" class:num aria-sort={ariaSort(k)}>
          <button type="button" class="th-btn" onclick={() => sortBy(k)}><span class:term={!!tipText} use:tip={tipText}>{label}</span><span class="sort" class:on={!!ariaSort(k)}><Icon name={ariaSort(k) === 'descending' ? 'down' : 'up'} size={14} /></span></button>
        </th>
      {/snippet}
      {#if gruppen.length}
        <div class="table">
          <table aria-label={t('steuern.meldungen')}>
            <thead>
              <tr>
                {@render kopf('meldung', t('meldungen.meldung'))}
                {@render kopf('frist', t('meldungen.frist'))}
                {@render kopf('zustand', t('meldungen.zustand'))}
                {@render kopf('betrag', t('meldungen.betrag'), true, t('meldungen.betrag.tip'))}
                <th scope="col">{t('meldungen.schritt')}</th>
              </tr>
            </thead>
            {#each gruppen as [j, jg, g] (j)}
              {#if jg.length}
                <tbody>
                  <tr class="gruppe">
                    <th scope="rowgroup" colspan="5">
                      <button type="button" class="fold" aria-expanded={!zu['j' + j]} onclick={() => (zu['j' + j] = !zu['j' + j])}><Icon name={zu['j' + j] ? 'right' : 'down'} size={14} />{t('meldungen.gruppe.jahr', { jahr: j })}</button>
                      <span class="anzahl">{t('tabelle.n', { n: jg.length })}</span>
                    </th>
                  </tr>
                  {#each zu['j' + j] ? [] : jg as z (z.key)}
                    <tr data-testid="zeile-{z.key}">
                      <td class="first"><a href={z.href}>{z.titel}</a><br /><span class="small quiet">{z.schritt}</span></td>
                      <td data-label={t('meldungen.frist')}>{z.frist ? datum(z.frist) : ''}</td>
                      <td data-label={t('meldungen.zustand')}><span class="status {zustandKlasse(z.zustand as never)}">{z.text}</span></td>
                      <td class="num amount" data-label={t('meldungen.betrag')}>{z.betrag === null ? '' : geld(z.betrag)}</td>
                      <td class="act"><a class="btn" href={z.href}>{t('frist.oeffnen')}</a></td>
                    </tr>
                  {/each}
                </tbody>
              {/if}
              {#if g.length}
              <tbody>
                <tr class="gruppe">
                  <th scope="rowgroup" colspan="5">
                    <button type="button" class="fold" aria-expanded={!zu[j]} onclick={() => (zu[j] = !zu[j])}><Icon name={zu[j] ? 'right' : 'down'} size={14} />{t('meldungen.gruppe', { jahr: j })}</button>
                    <span class="anzahl">{t('tabelle.n', { n: g.length })}</span>
                  </th>
                </tr>
                {#each zu[j] ? [] : g as z (z.meldung)}
                  <tr data-testid="zeile-{z.meldung}">
                    <td class="first"><a href={`#/steuern/${z.meldung}`}>{z.name}</a></td>
                    <td data-label={t('meldungen.frist')}>{z.frist ? datum(z.frist.due_on) : ''}</td>
                    <td data-label={t('meldungen.zustand')}><span class="status {klasse(z)}">{stand(z)}</span></td>
                    <td class="num amount" data-label={t('meldungen.betrag')}>{geld(z.amount)}</td>
                    <td class="act">
                      {#if aktion(z.action) && z.action.code !== 'keiner'}<a class="btn" href={ziel(z.action.href)} use:tip={z.action.text}>{aktion(z.action)}</a>{:else if freigabeFremd(z.action)}<a class="btn" href={`#/steuern/${z.meldung}`}>{t('frist.oeffnen')}</a>{:else}<span class="quiet">{t('meldungen.nichts')}</span>{/if}
                    </td>
                  </tr>
                {/each}
              </tbody>
              {/if}
            {/each}
          </table>
        </div>
      {:else}
        <p class="quiet">{zeilen.length || jahresZeilen.length ? t('meldungen.leer') : t('steuern.leer')}</p>
      {/if}
      <p class="actions left extern"><a class="btn" href="#/steuern/meldungen/extern">{t('extern.knopf')}</a><span class="quiet">{t('extern.wozu')}</span></p>
    {:else if tab === 'hinweise'}
      <Hinweise />
    {:else if tab === 'verwaltung'}
      <Verwaltung />
    {:else}
      <Einstellungen />
    {/if}
  </section>
  {#if tab === 'meldungen' && s[2] === 'extern'}<Extern {zeilen} />{/if}
{/if}

<style>
  .achse {
    list-style: none;
    margin: 0;
    padding: 0;
    max-width: 920px;
  }
  .achse > li {
    display: grid;
    grid-template-columns: 130px 13px minmax(0, 1fr);
    gap: 0 var(--s4);
    position: relative;
  }
  .achse > li::before {
    content: '';
    position: absolute;
    left: calc(130px + var(--s4) + 6px);
    top: 0;
    bottom: 0;
    width: 1px;
    background: var(--line);
  }
  .wann {
    display: grid;
    align-content: start;
    padding-top: var(--s4);
    text-align: right;
  }
  .punkt {
    position: relative;
    z-index: 1;
    width: 13px;
    height: 13px;
    margin-top: 21px;
    border-radius: 50%;
    background: var(--dot);
    box-shadow: 0 0 0 4px var(--bg);
  }
  .punkt.attn {
    background: var(--attn);
  }
  .punkt.an {
    background: var(--accent);
  }
  .punkt.hollow {
    background: var(--bg);
    box-shadow:
      inset 0 0 0 1.5px var(--ink-2),
      0 0 0 4px var(--bg);
  }
  .was {
    display: flex;
    justify-content: space-between;
    align-items: center;
    gap: var(--s4);
    padding: var(--s3) 0 var(--s5);
    min-width: 0;
  }
  .was p {
    margin: var(--s1) 0 0;
  }
  .name {
    font-size: var(--fs-lg);
    font-weight: var(--fw-semibold);
  }
  a.name {
    text-decoration: none;
  }
  a.name:hover {
    text-decoration: underline;
  }
  .was .btn {
    flex: none;
  }
  .klein {
    font-size: var(--fs-xs);
  }
  .extern {
    margin-top: var(--s5);
    align-items: center;
  }
  @media (max-width: 760px) {
    .achse > li {
      grid-template-columns: 13px minmax(0, 1fr);
      gap: 0 var(--s3);
    }
    .achse > li::before {
      left: 6px;
    }
    .wann {
      grid-column: 2;
      grid-row: 1;
      display: flex;
      gap: var(--s2);
      align-items: baseline;
      text-align: left;
      padding-top: var(--s3);
    }
    .punkt {
      grid-row: 1;
      grid-column: 1;
      margin-top: 17px;
    }
    .was {
      grid-column: 2;
      grid-row: 2;
      flex-wrap: wrap;
      padding-top: var(--s1);
    }

  }
</style>
