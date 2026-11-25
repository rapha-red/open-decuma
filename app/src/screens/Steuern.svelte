<script lang="ts">
  // Steuern with the tabs Fristen (a time axis of the Meldezeiträume with Frist, state and next
  // step), Meldungen (every Meldung grouped by year, filters by year and state, the most important
  // step above) and Einstellungen (sentences). Any other segment is one Meldung.
  import { untrack } from 'svelte'
  import { query } from '../lib/api'
  import { t, datum } from '../lib/i18n.svelte'
  import { route, seg, setQuery } from '../lib/router.svelte'
  import { tip } from '../lib/tip'
  import { geld } from '../lib/buch'
  import { heute } from '../lib/mandant'
  import type { Key } from '../lib/strings'
  import { freigabeFremd, fristKey, fristTitel, fristZiel, meldungListe, meldungVon, zustandText, zustandKlasse, aktion, type Frist, type Meldungszeile, type Schritt } from '../lib/steuern'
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
  import { jahrMeldung } from '../lib/jahr'
  import { app } from '../lib/app.svelte'
  import Verwaltung from './Verwaltung.svelte'

  const TABS = ['fristen', 'meldungen', 'einstellungen', 'verwaltung'] as const
  const s = $derived(seg())
  const tab = $derived(TABS.find((x) => x === s[1]))

  let zeilen = $state<Meldungszeile[]>([])
  let zuerst = $state<Schritt | null>(null)
  let fristen = $state<Frist[]>([])
  let error = $state<unknown>(null)
  const jahr = Number(heute().slice(0, 4))
  let neu = $state(0)
  /** The yearly returns of this Mandant: a Kapitalgesellschaft keeps books; a natural person with an EÜR has the EÜR. */
  const jahresarten = $derived(app.info?.mandantenart === 'juristische_person' ? (['ust', 'kst', 'gewst', 'ebilanz'] as const) : app.info?.bilanz === false ? (['ust', 'euer'] as const) : (['ust', 'ebilanz'] as const))
  $effect(() => {
    void neu
    if (tab === 'einstellungen' || tab === 'verwaltung' || !tab) return
    meldungListe().then((r) => ((zeilen = r.zeilen), (zuerst = r.naechster_schritt), (error = null)), (e) => (error = e))
  })
  $effect(() => {
    if (tab !== 'fristen') return
    // the coming Fristen: last year's periods whose Frist runs into this year, and this year's
    Promise.all([jahr - 1, jahr].map((j) => query('fristen.liste', { jahr: j }).then((r) => r.fristen, () => [] as Frist[]))).then((fs) => (fristen = fs.flat()))
  })
  // Back from the sheet "extern abgegeben": the list shows the new state.
  $effect(() => {
    if (tab === 'meldungen' && !s[2]) untrack(() => neu++)
  })

  const zeile = (f: Frist) => zeilen.find((z) => z.meldung === meldungVon(f))
  /** Upcoming, plus what is passed and still waits on the person; the next twelve. */
  const kommende = $derived(
    fristen
      .filter((f) => f.tage >= 0 || ['entwurf', 'freigegeben', 'berichtigung_noetig'].includes(zeile(f)?.zustand ?? ''))
      .sort((a, b) => a.abgabe_bis.localeCompare(b.abgabe_bis))
      .slice(0, 12),
  )
  /** "bereit zur Freigabe" is an Entwurf whose step is the Freigabe. */
  const stand = (z: Meldungszeile | undefined) => zustandText(z?.zustand, z?.aktion.code)
  const klasse = (z: Meldungszeile | undefined) => zustandKlasse(z?.zustand, z?.aktion.code)
  const ziel = (h: string | null | undefined) => (h ? (h.startsWith('#') ? h : '#' + h) : undefined)
  const wann = (f: Frist) => (f.tage === 0 ? t('frist.heute') : f.tage === 1 ? t('frist.morgen') : f.tage > 0 ? t('frist.in_tagen', { n: f.tage }) : t('frist.vor_tagen', { n: -f.tage }))

  // Meldungen: grouped by year, filtered in the URL.
  const fJahr = $derived(route.query['f.jahr'] ?? '')
  const fZustand = $derived(route.query['f.zustand'] ?? '')
  const jahre = $derived([...new Set(zeilen.map((z) => z.jahr))].sort((a, b) => b.localeCompare(a)))
  const gefiltert = $derived(zeilen.filter((z) => (!fJahr || String(z.jahr) === fJahr) && (!fZustand || z.zustand === fZustand)))
  // Sorting within each year, in the URL like the filters: a column key, descending with a leading '-'.
  const sort = $derived(route.query.sort ?? '')
  const SORT: Record<string, (z: Meldungszeile) => string | number> = {
    meldung: (z) => z.von,
    frist: (z) => z.frist?.abgabe_bis ?? '',
    zustand: (z) => stand(z),
    betrag: (z) => Number(z.betrag),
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
  const gruppen = $derived(jahre.map((j) => [j, sortiert(gefiltert.filter((z) => z.jahr === j))] as const).filter(([, g]) => g.length))
  let zu = $state<Record<string, boolean>>({})
  const ZUSTAENDE = ['entwurf', 'freigegeben', 'uebermittelt', 'berichtigung_noetig', 'entfaellt'] as const
</script>

{#if s[1] === 'jahresabschluss'}
  {#key s[2]}<Jahresabschluss />{/key}
{:else if !tab}
  {#key s[1]}{#if s[1].startsWith('zm-')}<Zm id={s[1]} />{:else if jahrMeldung(s[1])}<Jahreserklaerung id={s[1]} />{:else}<Meldung id={s[1]} />{/if}{/key}
{:else}
  <section class="page">
    <div class="page-head"><h1>{t('nav.steuern')}</h1></div>
    <nav class="tabs" aria-label={t('nav.steuern')}>
      {#each TABS as x}<a href={`#/steuern/${x}`} aria-current={tab === x ? 'page' : undefined} use:tip={t(`steuern.${x}.tip` as Key)}>{t(`steuern.${x}` as Key)}</a>{/each}
      {#if app.info?.bilanz !== false && app.info?.mandantenart === 'juristische_person'}<a href="#/steuern/jahresabschluss" use:tip={t('steuern.jahresabschluss.tip')}>{t('steuern.jahresabschluss')}</a>{/if}
    </nav>
    <Refusal {error} />
    {#if tab === 'fristen' || tab === 'meldungen'}<Klein kurz />{/if}

    {#if tab === 'fristen'}
      <ol class="achse" aria-label={t('steuern.fristen')}>
        {#each kommende as f, i (fristKey(f))}
          {@const z = zeile(f)}
          <li data-testid="frist-{fristKey(f)}">
            <div class="wann"><strong>{datum(f.abgabe_bis)}</strong><span class="quiet">{wann(f)}</span></div>
            <div class="punkt {klasse(z)}" class:attn={f.lage !== 'offen' && z && z.zustand !== 'uebermittelt' && z.zustand !== 'entfaellt'}></div>
            <div class="was">
              <div>
                {#if z}<a class="name" href={`#/steuern/${z.meldung}`}>{z.bezeichnung}</a>{:else if fristZiel(f)}<a class="name" href={fristZiel(f)}>{fristTitel(f)}</a>{:else}<span class="name">{fristTitel(f)}</span>{/if}
                <p>
                  {#if meldungVon(f)}<span class="status {klasse(z)}">{stand(z)}</span>{/if}
                  {#if z}<span class="quiet"> · {t(f.meldungsart === 'zusammenfassende_meldung' ? 'zm.sum' : Number(z.betrag) < 0 ? 'meldung.erstattung' : 'meldung.zahllast')} {geld(f.meldungsart === 'zusammenfassende_meldung' ? z.betrag : String(z.betrag).replace('-', ''))}</span>{/if}
                </p>
                {#if f.dauerfristverlaengerung || f.feiertagspruefung === 'ohne_feiertagspruefung'}
                  <p class="quiet klein">
                    {#if f.dauerfristverlaengerung}{t('frist.dfv')}{/if}
                    {#if f.dauerfristverlaengerung && f.feiertagspruefung === 'ohne_feiertagspruefung'}{' · '}{/if}
                    {#if f.feiertagspruefung === 'ohne_feiertagspruefung'}<button type="button" class="mark term" use:tip={f.hinweis}>{t('frist.ohne_feiertage')}</button>{/if}
                  </p>
                {/if}
                {#if f.folge && !z?.transferticket && z?.zustand !== 'entfaellt'}<p class="note attn">{(z && Number(z.betrag) <= 0 && f.folge_ohne_zahllast) || f.folge}</p>{/if}
              </div>
              {#if z && aktion(z.aktion) && z.aktion.code !== 'keiner'}
                <a class="btn" class:primary={i === 0} href={ziel(z.aktion.href)} use:tip={z.aktion.text}>{aktion(z.aktion)}</a>
              {:else if z}
                <a class="btn" class:primary={i === 0} href={`#/steuern/${z.meldung}`}>{t('frist.oeffnen')}</a>
              {:else if !meldungVon(f)}
                <a class="btn" class:primary={i === 0} href="#/steuern/verwaltung">{t('frist.oeffnen')}</a>
              {/if}
            </div>
          </li>
        {/each}
      </ol>
    {:else if tab === 'meldungen'}
      {#if zuerst && zuerst.code !== 'keiner' && !freigabeFremd(zuerst)}<Naechster text={zuerst.text} action={aktion(zuerst) || undefined} href={ziel(zuerst.href)} attn={zuerst.code !== 'freigeben'} />{/if}
      <section class="jahres" data-testid="jahreserklaerungen">
        {#each [jahr - 1, jahr] as j (j)}
          <p><span class="term" use:tip={t('je.liste.tip')}>{t('je.liste', { jahr: j })}</span>{#each jahresarten as a (a)}{' · '}<a href={`#/steuern/${a}-${j}`}>{t(`je.titel.${a}` as Key, { jahr: '' }).trim()}</a>{/each}</p>
        {/each}
      </section>
      <div class="toolbar">
        <label class="field inline"><span class="sr">{t('meldungen.jahr')}</span>
          <select value={fJahr} onchange={(e) => setQuery({ 'f.jahr': e.currentTarget.value || undefined })}>
            <option value="">{t('meldungen.jahr')}: {t('tabelle.alle')}</option>
            {#each jahre as j}<option value={String(j)}>{j}</option>{/each}
          </select>
        </label>
        <label class="field inline"><span class="sr">{t('meldungen.zustand')}</span>
          <select value={fZustand} onchange={(e) => setQuery({ 'f.zustand': e.currentTarget.value || undefined })}>
            <option value="">{t('meldungen.zustand')}: {t('tabelle.alle')}</option>
            {#each ZUSTAENDE as z}<option value={z}>{zustandText(z)}</option>{/each}
          </select>
        </label>
        <span class="quiet treffer" aria-live="polite">{fJahr || fZustand ? t('tabelle.n_von_m', { n: gefiltert.length, m: zeilen.length }) : t('tabelle.n', { n: zeilen.length })}</span>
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
            {#each gruppen as [j, g] (j)}
              <tbody>
                <tr class="gruppe">
                  <th scope="rowgroup" colspan="5">
                    <button type="button" class="fold" aria-expanded={!zu[j]} onclick={() => (zu[j] = !zu[j])}><Icon name={zu[j] ? 'right' : 'down'} size={14} />{t('meldungen.gruppe', { jahr: j })}</button>
                    <span class="anzahl">{t('tabelle.n', { n: g.length })}</span>
                  </th>
                </tr>
                {#each zu[j] ? [] : g as z (z.meldung)}
                  <tr data-testid="zeile-{z.meldung}">
                    <td class="first"><a href={`#/steuern/${z.meldung}`}>{z.bezeichnung}</a></td>
                    <td data-label={t('meldungen.frist')}>{z.frist ? datum(z.frist.abgabe_bis) : ''}</td>
                    <td data-label={t('meldungen.zustand')}><span class="status {klasse(z)}">{stand(z)}</span></td>
                    <td class="num amount" data-label={t('meldungen.betrag')}>{geld(z.betrag)}</td>
                    <td class="act">
                      {#if aktion(z.aktion) && z.aktion.code !== 'keiner'}<a class="btn" href={ziel(z.aktion.href)} use:tip={z.aktion.text}>{aktion(z.aktion)}</a>{:else if freigabeFremd(z.aktion)}<a class="btn" href={`#/steuern/${z.meldung}`}>{t('frist.oeffnen')}</a>{:else}<span class="quiet">{t('meldungen.nichts')}</span>{/if}
                    </td>
                  </tr>
                {/each}
              </tbody>
            {/each}
          </table>
        </div>
      {:else}
        <p class="quiet">{zeilen.length ? t('meldungen.leer') : t('steuern.leer')}</p>
      {/if}
      <p class="actions left extern"><a class="btn" href="#/steuern/meldungen/extern">{t('extern.knopf')}</a><span class="quiet">{t('extern.wozu')}</span></p>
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
  .jahres p {
    margin: var(--s1) 0;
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
