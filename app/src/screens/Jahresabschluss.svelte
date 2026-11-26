<script lang="ts">
  import Glosse from '../lib/Glosse.svelte'
  // The Jahresabschluss of one Wirtschaftsjahr as a workbook (#131, prototype
  // #/steuern/jahresabschluss/:jahr and its steps): progress line, one "Nächster Schritt", one
  // plain sentence per step. Überblick (dates and size class), Vorbereiten (the checks),
  // Abschlussbuchungen (computed, asked, flagged; the Steuerrückstellungen last), Bilanz und GuV
  // (aufstellen; the drill-down behind every Konto), Feststellen, Offenlegen, Jahr abschließen
  // (lock, Saldenvortrag, Berichtigung, Aufbewahrung). A locked year shows the same steps read-only.
  // Everything is computed by the instance (abschluss.arbeitsmappe and the Commands of ADR 0042).
  import { reiter } from '../lib/reiter'
  import { untrack } from 'svelte'
  import { command, query, Problem, type QueryResult, type Warnung } from '../lib/api'
  import { t, datum } from '../lib/i18n.svelte'
  import { seg, href, go } from '../lib/router.svelte'
  import { tip } from '../lib/tip'
  import { geld, cent, dezimal } from '../lib/buch'
  import { heute } from '../lib/mandant'
  import { toast } from '../lib/toast.svelte'
  import { speichern } from '../lib/liste'
  import { known } from '../lib/routes'
  import { app, seiteVon } from '../lib/app.svelte'
  import type { Key } from '../lib/strings'
  import Naechster from '../lib/Naechster.svelte'
  import Refusal from '../lib/Refusal.svelte'
  import Warnungen from '../lib/Warnungen.svelte'
  import Confirm from '../lib/Confirm.svelte'
  import Icon from '../lib/Icon.svelte'
  import Baum, { type Knoten } from '../lib/Baum.svelte'
  import Drill from './Drill.svelte'
  import Crumbs from '../lib/Crumbs.svelte'
  import type { Snippet } from 'svelte'

  /** The tab bar of Steuern, which this page keeps (D-161). */
  let { tabs }: { tabs?: Snippet } = $props()

  type AM = QueryResult<'abschluss.arbeitsmappe'>
  type VS = AM['vorschlaege'][number]
  type JA = QueryResult<'jahresabschluss.lesen'>
  type SV = QueryResult<'jahr.saldenvortrag'>
  const SCHRITTE = ['vorbereiten', 'buchungen', 'bilanz', 'feststellen', 'uebermitteln', 'jahreswechsel'] as const
  type Schritt = (typeof SCHRITTE)[number] | 'uebersicht'
  const STEUERN = ['gewerbesteuer', 'koerperschaftsteuer', 'solidaritaetszuschlag']
  // The reserve of a UG follows the taxes; it never holds them back.
  const UG = ['ug_gewinnvortrag', 'ug_ruecklage']

  const s = $derived(seg())
  const jahr = $derived(Number(s[2]) || Number(heute().slice(0, 4)) - 1)
  // Without a year in the route: the year before the instance's today (heute() is the instance's
  // day, not the browser's), the latest year whose closing is due; when Decuma keeps the books only
  // from this year (a conflict: the year before is made outside Decuma), the first year with books.
  $effect(() => {
    if (s[2]) return
    const j = jahr
    query('abschluss.arbeitsmappe', { jahr: j }).then(
      () => go(`/steuern/jahresabschluss/${j}`),
      (e) => go(`/steuern/jahresabschluss/${e instanceof Problem && e.code === 'conflict' ? j + 1 : j}`),
    )
  })
  const base = $derived(`/steuern/jahresabschluss/${jahr}`)
  const schritt = $derived<Schritt>((SCHRITTE as readonly string[]).includes(s[3]) ? (s[3] as Schritt) : 'uebersicht')
  const chain = $derived(schritt === 'bilanz' ? s.slice(4) : [])
  const zr = $derived({ zr: 'eigen', von: `${jahr}-01-01`, bis: `${jahr}-12-31` })
  const c = (x: string | number | null | undefined) => cent(x == null ? x : String(x))

  let am = $state<AM | null>(null)
  let error = $state<unknown>(null)
  let aktionError = $state<unknown>(null)
  let warn = $state<Warnung[] | undefined>()
  let neu = $state(0)
  // read again on every step: a Buchung elsewhere may have changed the year
  $effect(() => {
    void jahr
    untrack(() => (am = null))
  })
  $effect(() => {
    void neu
    void schritt
    const j = jahr
    if (!s[2]) return
    query('abschluss.arbeitsmappe', { jahr: j }).then(
      (x) => j === jahr && ((am = x), (error = null)),
      (e) => j === jahr && ((am = null), (error = e)),
    )
  })
  $effect(() => {
    void schritt
    untrack(() => ((aktionError = null), (warn = undefined)))
  })
  const namen = $state<Record<string, string>>({})
  // Konten of the Gewinnrücklagen (Passiva A.III), for the Einstellung of the resolution
  let ruecklagenkonten = $state<{ nummer: string; bezeichnung: string }[]>([])
  query('kontenplan.lesen', {}).then((p) => {
    const alle = p.klassen.flatMap((k) => k.konten)
    alle.forEach((k) => (namen[k.nummer] = k.bezeichnung))
    ruecklagenkonten = alle.filter((k) => k.position?.startsWith('passiva.A.III'))
  }, () => {})
  const kname = (k: string) => namen[k] ?? k

  const gesperrt = $derived(am?.sperre === 'gesperrt')
  const berichtigung = $derived(am?.sperre === 'berichtigung')
  const fertig = (x: string) => am?.schritte.find((y) => y.schritt === x)?.zustand === 'erledigt'
  const erledigt = $derived(am ? am.schritte.filter((x) => x.zustand === 'erledigt').length : 0)
  const naechster = $derived.by(() => {
    if (!am) return null
    if (berichtigung) return { text: t('ja.ns.berichtigung'), action: t('ja.s.jahreswechsel'), href: `#${base}/jahreswechsel` }
    if (gesperrt || !am.naechster_schritt) return { text: t('ja.ns.fertig', { jahr, next: jahr + 1 }) }
    const n = am.naechster_schritt
    return { text: t(`ja.ns.${n}` as Key), action: t(`ja.s.${n}` as Key), href: `#${base}/${n}`, attn: n === 'vorbereiten' }
  })

  async function tun(f: () => Promise<{ warnungen?: Warnung[] } | unknown>, ok?: string) {
    aktionError = null
    try {
      const r = (await f()) as { warnungen?: Warnung[] } | null
      warn = r?.warnungen
      if (ok) toast(ok)
      neu++
      return r
    } catch (e) {
      aktionError = e
    }
  }
  const angabe = (schluessel: string, wert: unknown) => tun(() => command('abschluss.angabe', { jahr, schluessel, wert }), t('ja.b.angabe.done'))

  // ---- Überblick: dates and the size class ----
  const TERMINE = ['aufstellung', 'aufstellung_spaetestens', 'feststellung', 'offenlegung'] as const
  const getan = $derived<Record<string, string | null | undefined>>({
    aufstellung: am?.jahresabschluss?.aufgestellt_am?.slice(0, 10),
    feststellung: am?.feststellung,
    offenlegung: am?.offenlegung,
  })
  const gk = $derived(am?.groessenklasse)
  let anzahl = $state('')
  let holdingKlasse = $state<'' | 'kleinst' | 'klein'>('')
  const frageAn = $derived(gk?.fragen.some((f) => /Arbeitnehmer|employees/.test(f)))
  const frageVj = $derived(gk?.fragen.some((f) => /Vorjahr|previous|gegründet|founded/.test(f)))
  const frageHolding = $derived(gk?.fragen.some((f) => /Beteiligungen|participations|Holding/i.test(f)))

  // ---- Vorbereiten: the checks; a place of the instance that is no route of the app maps to its screen ----
  const ORTE: Record<string, string> = { '#/bank': '#/ausgaben/zahlungen', '#/offene-posten': '#/auswertungen/offene-posten', '#/buchungen': '#/auswertungen/journal' }
  const ort = (o: string) => ORTE[o] ?? ((seiteVon(o.replace(/^#/, '').split('?')[0]) || known(o.replace(/^#/, '').split('?')[0])) ? o : undefined)
  const offen = $derived(am?.pruefungen.filter((p) => p.stand === 'offen') ?? [])
  const hinweise = $derived(am?.pruefungen.filter((p) => p.stand === 'hinweis') ?? [])
  const STAND: Record<string, string> = { geprueft: 'an', hinweis: '', offen: 'attn' }

  // ---- Abschlussbuchungen ----
  let auf = $state<Record<string, boolean>>({})
  let eingabe = $state<Record<string, string>>({})
  const betrag = (x: VS) => x.zeilen.filter((z) => z.seite === 'soll').reduce((a, z) => a + (c(z.betrag) ?? 0), 0)
  const istOffen = (x: VS) => auf[x.schluessel] ?? (x.zustand === 'frage' || x.zustand === 'ueberholt' || x.art === 'markiert')
  const berechnete = $derived(am?.vorschlaege.filter((x) => x.art === 'berechnet' && x.zustand === 'vorgeschlagen' && x.zeilen.length) ?? [])
  /** Answer of an asked entry: the Angabe it names (a percent or an amount; left empty, the proposal from the own books is confirmed), else an amount under its own key. */
  function angeben(x: VS) {
    const w = (eingabe[x.schluessel] ?? '').trim()
    const f = x.frage
    if (f?.feld === 'prozent') return angabe(f.schluessel, { prozent: w.replace(',', '.') })
    if (f && !w && f.vorschlag != null) return angabe(f.schluessel, { betrag: String(f.vorschlag) })
    return angabe(f?.schluessel ?? x.schluessel, { betrag: dezimal(c(w) ?? 0) })
  }

  // ---- Bilanz und GuV ----
  let ja = $state<JA | null>(null)
  let vorschau = $state(false)
  /** Entries computed and not posted yet: only then a preview differs from the books. */
  const offeneEintraege = $derived(am?.vorschlaege.some((x) => x.zustand === 'vorgeschlagen' && x.zeilen.length) ?? false)
  let form = $state<'' | 'kleinst' | 'klein'>('')
  $effect(() => {
    void neu
    if (schritt !== 'bilanz' && schritt !== 'feststellen') return
    const p = { jahr, vorschau: schritt === 'bilanz' && vorschau && offeneEintraege && !gesperrt, ...(form ? { form } : {}) }
    query('jahresabschluss.lesen', p).then(
      (x) => (ja = x),
      (e) => ((ja = null), (aktionError = e)),
    )
  })
  type K = { position: string; bezeichnung: string; wert: string | number; vergleich: string | number; summe: boolean; kinder: K[]; konten: Knoten['konten']; davon?: Knoten['davon'] }
  const baum = (k: K): Knoten => ({ id: k.position, bezeichnung: k.bezeichnung, wert: k.wert, vergleich: k.vergleich, summe: k.summe, kinder: k.kinder.map(baum), konten: k.konten, davon: k.davon })
  const kontoHref = (k: string) => href(`${base}/bilanz/${k}`, zr)
  const cols = $derived<[string, string?]>([datum(`${jahr}-12-31`), datum(`${jahr - 1}-12-31`)])
  let baumAuf = $state<Record<string, boolean>>({})
  const summe = (l: K[]) => l.reduce((a, k) => a + (c(k.wert) ?? 0), 0)
  const summeV = (l: K[]) => l.reduce((a, k) => a + (c(k.vergleich) ?? 0), 0)
  const verm = $derived((ja?.werte.vermerke ?? {}) as Record<string, string | number | { betrag?: string; keine?: boolean } | null>)
  const proben = $derived(Object.entries((ja?.werte.summenproben ?? {}) as Record<string, boolean>))
  async function pdf() {
    const x = await query('jahresabschluss.lesen', { jahr, format: 'pdf' })
    if (!x.datei) return
    const bytes = Uint8Array.from(atob(x.datei.inhalt), (ch) => ch.charCodeAt(0))
    speichern(new Blob([bytes], { type: x.datei.medientyp }), x.datei.dateiname)
  }
  const vermerk = (v: string | number | { betrag?: string; keine?: boolean } | null | undefined) =>
    v == null ? t('ja.v.frage') : typeof v === 'object' ? (v.keine || !c(v.betrag) ? t('ja.v.keine') : geld(v.betrag)) : geld(v)

  // ---- Feststellen ----
  let beschlussAm = $state(heute())
  let ausschuettung = $state('')
  let ruecklage = $state('')
  let ruecklagenkonto = $state('')
  let festErgebnis = $state<{ verwendbar: string | number; vortrag: string | number } | null>(null)
  async function feststellen(e: SubmitEvent) {
    e.preventDefault()
    if (!am?.jahresabschluss) return
    const r = (await tun(
      () =>
        command('jahresabschluss.feststellung_vermerken', {
          jahr,
          hash: am!.jahresabschluss!.hash,
          beschluss_am: beschlussAm,
          ...(c(ausschuettung) ? { ausschuettung: dezimal(c(ausschuettung)!) } : {}),
          ...(c(ruecklage) ? { einstellung_gewinnruecklagen: dezimal(c(ruecklage)!), ruecklagenkonto } : {}),
        }),
      t('ja.f.done'),
    )) as { verwendbar: string | number; vortrag: string | number } | undefined
    if (r) festErgebnis = r
  }

  // ---- Offenlegen ----
  let weg = $state<'' | 'hinterlegung' | 'veroeffentlichung'>('')
  let offenAm = $state(heute())
  const kleinst = $derived(gk?.klasse === 'kleinst')

  // ---- Jahr abschließen ----
  let sv = $state<SV | null>(null)
  $effect(() => {
    void neu
    if (schritt !== 'jahreswechsel') return
    query('jahr.saldenvortrag', { jahr }).then(
      (x) => (sv = x),
      (e) => ((sv = null), (aktionError = e)),
    )
  })
  let frage = $state(false)
  let grund = $state('')
  // closing with open checks: the person confirms and gives the reason (ja-wechsel-019)
  let bestaetigt = $state(false)
  let festGrund = $state('')
  let noetig = $state<string[]>([])
  const vorBlock = $derived(am ? am.schritte.filter((x) => ['vorbereiten', 'buchungen', 'bilanz'].includes(x.schritt)) : [])
  const kannFest = $derived(!!am && !gesperrt && !berichtigung && vorBlock.every((x) => x.zustand === 'erledigt' || x.schritt === 'vorbereiten') && !!sv && sv.summe_soll === sv.summe_haben)
  const meldungText = (m: unknown) => (typeof m === 'string' ? m : ((m as { bezeichnung?: string; meldung?: string })?.bezeichnung ?? (m as { meldung?: string })?.meldung ?? ''))
</script>

<section class="page">
  {#if tabs}{@render tabs()}{/if}
  <Crumbs trail={[[t('nav.steuern'), '#/steuern/fristen'], [t('steuern.meldungen'), '#/steuern/meldungen']]} current={t('ja.titel', { jahr })} />
  <div class="page-head">
    <div>
      <h1>{t('ja.titel', { jahr })}</h1>
      <p class="quiet">
        {t('ja.meta', { von: datum(`${jahr}-01-01`), bis: datum(`${jahr}-12-31`) })}
        {#if gk?.klasse}{' · '}<span use:tip={t('ja.gr.tip')}>{t(`ja.gr.${gk.klasse}` as Key)}</span>{/if}
        {#if gesperrt}{' · '}<span class="status an">{t('ja.gesperrt')}</span>{:else if berichtigung}{' · '}<span class="status attn">{t('ja.berichtigung')}</span>{/if}
      </p>
    </div>
    <div class="jahre" role="group" aria-label={t('av.jahr')}>
      <a class="btn" href={`#/steuern/jahresabschluss/${jahr - 1}`} aria-label={String(jahr - 1)}><Icon name="back" size={14} />{jahr - 1}</a>
      <a class="btn" href={`#/steuern/jahresabschluss/${jahr + 1}`} aria-label={String(jahr + 1)}>{jahr + 1}<Icon name="right" size={14} /></a>
    </div>
  </div>
  <Refusal {error} />

  {#if am}
    {#if naechster && schritt === 'uebersicht'}<Naechster {...naechster} />{/if}
    {#if gesperrt}<p class="note" data-testid="gesperrt">{t('ja.lesend')}</p>{/if}

    <div class="fortschritt" role="progressbar" aria-valuemin="0" aria-valuemax={SCHRITTE.length} aria-valuenow={erledigt} aria-label={t('ja.fortschritt', { n: erledigt, m: SCHRITTE.length })}><span style="width: {(erledigt / SCHRITTE.length) * 100}%"></span></div>
    <nav class="tabs schritte" use:reiter aria-label={t('ja.schritte')}>
      <a href={`#${base}`} aria-current={schritt === 'uebersicht' ? 'page' : undefined}>{t('ja.s.uebersicht')}</a>
      {#each SCHRITTE as x, i (x)}
        <a href={`#${base}/${x}`} aria-current={schritt === x ? 'page' : undefined}><span class="nr" class:ok={fertig(x)} aria-label={fertig(x) ? t('ja.erledigt') : t('ja.offen')}>{#if fertig(x)}<Icon name="check" size={12} />{:else}{i + 1}{/if}</span>{t(`ja.s.${x}` as Key)}</a>
      {/each}
    </nav>
    <p class="lead"><span>{t(`ja.s.${schritt}.line` as Key)}</span><span class="small quiet">{t('ja.fortschritt', { n: erledigt, m: SCHRITTE.length })}</span></p>
    <Refusal error={aktionError} />
    <Warnungen warnungen={warn} />

    {#if schritt === 'uebersicht'}
      {#if am.termine}
        <section class="block">
          <h2><span use:tip={t('ja.zeit.tip')}>{t('ja.zeit')}</span></h2>
          <ol class="plain achse">
            <li class="done"><strong>{datum(am.stichtag)}</strong><span>{t('ja.t.stichtag')}</span><span></span></li>
            {#each TERMINE as x (x)}
              {@const tag = (am.termine as unknown as Record<string, string | null>)[x]}
              {#if tag}
                <li class:done={!!getan[x]} data-testid="termin-{x}">
                  <strong>{datum(tag)}</strong>
                  <span use:tip={t(`ja.t.${x}.tip` as Key)}>{t(`ja.t.${x}` as Key)}</span>
                  <span class="status" class:an={!!getan[x]}>{getan[x] ? t('ja.t.am', { datum: datum(getan[x]) }) : t('ja.offen')}</span>
                </li>
              {/if}
            {/each}
          </ol>
        </section>
      {/if}
      {#if gk}
        <section class="block">
          <h2><span use:tip={t('ja.gr.tip')}>{t('ja.gr')}</span>: {gk.klasse ? t(`ja.gr.${gk.klasse}` as Key) : t('ja.gr.offen')}</h2>
          <div class="table">
            <table aria-label={t('ja.gr')}>
              <thead><tr><th scope="col">{t('ja.gr.merkmal')}</th><th scope="col" class="num">{datum(am.stichtag)}</th><th scope="col" class="num">{datum(`${jahr - 1}-12-31`)}</th></tr></thead>
              <tbody>
                {#each [['bilanzsumme', 'ja.gr.bilanzsumme'], ['umsatzerloese', 'ja.gr.umsatz'], ['arbeitnehmer', 'ja.gr.an']] as [k, l] (k)}
                  {@const fmt = (v: string | number | undefined) => (v == null ? '–' : k === 'arbeitnehmer' ? String(v) : geld(v))}
                  <tr>
                    <td class="first">{t(l as Key)}</td>
                    <td class="num amount">{fmt((gk.merkmale as Record<string, string | number>)[k])}</td>
                    <td class="num"><span class="m-lab">{datum(`${jahr - 1}-12-31`)}:&nbsp;</span>{fmt((gk.vorjahr as Record<string, string | number> | null)?.[k])}</td>
                  </tr>
                {/each}
              </tbody>
            </table>
          </div>
          {#if gk.fragen.length && !gesperrt}
            <div class="frage">
              <h3>{t('ja.gr.fragen')}</h3>
              {#if frageAn}
                <form class="inline-form" onsubmit={(e) => (e.preventDefault(), angabe('arbeitnehmer', { anzahl: anzahl.replace(',', '.') }))}>
                  <div class="field"><label for="gr-an"><span use:tip={t('ja.gr.an.tip')}>{t('ja.gr.an.frage')}</span></label><input id="gr-an" inputmode="decimal" bind:value={anzahl} required /></div>
                  <button class="btn">{t('ja.antworten')}</button>
                </form>
              {/if}
              {#if frageVj}
                <p>{t('ja.gr.vj.frage')}</p>
                <div class="actions left">
                  <button type="button" class="btn" onclick={() => angabe('vorjahr', { neugruendung: true })}>{t('av.ja')}</button>
                  <button type="button" class="btn" onclick={() => toast(t('ja.gr.vj.nein.line'))}>{t('ja.gr.vj.nein')}</button>
                </div>
              {/if}
              {#if frageHolding}
                <p><span use:tip={t('ja.gr.holding.tip')}>{t('ja.gr.holding.frage')}</span> <span class="mark">{t('ja.m.label')}</span></p>
                <div class="actions left">
                  <button type="button" class="btn" onclick={() => angabe('holding', { nur_beteiligungen: false })}>{t('av.nein')}</button>
                </div>
                <fieldset>
                  <legend>{t('av.ja')}: {t('ja.gr.holding.klasse')}</legend>
                  <label class="check"><input type="radio" name="hk" value="kleinst" bind:group={holdingKlasse} /> <span><Glosse text={t('ja.gr.kleinst')} imLink /></span></label>
                  <label class="check"><input type="radio" name="hk" value="klein" bind:group={holdingKlasse} /> <span>{t('ja.gr.klein')}</span></label>
                  <button type="button" class="btn" disabled={!holdingKlasse} onclick={() => angabe('holding', { nur_beteiligungen: true, klasse: holdingKlasse })}>{t('ja.antworten')}</button>
                </fieldset>
              {/if}
            </div>
          {/if}
        </section>
        <section class="block">
          <h2>{t('ja.best')}</h2>
          <p>{t(gk.klasse === 'kleinst' ? 'ja.best.kleinst' : 'ja.best.klein')}</p>
        </section>
      {/if}
    {:else if schritt === 'vorbereiten'}
      <p class="note" class:attn={offen.length > 0}>{offen.length ? t('ja.p.sum.offen', { n: offen.length }) : hinweise.length ? t('ja.p.sum.hinweis', { m: hinweise.length }) : t('ja.p.sum.ok')}</p>
      <ul class="plain checks">
        {#each am.pruefungen as p, i (i)}
          <li data-testid="pruefung-{p.schluessel}">
            <span class="status {STAND[p.stand]}">{t(`ja.p.${p.stand}` as Key)}</span>
            <span>{p.text}{#if app.profi && p.steuerschluessel}{' '}<span class="quiet mono" data-testid="pruefung-schluessel">{p.steuerschluessel}</span>{/if}{#if p.markierung}<br /><span class="mark">{t('ja.m.label')}:</span> <span class="quiet">{t(`ja.m.${p.markierung}` as Key)}</span>{/if}
              {#if p.posten.length}<ul class="posten">{#each p.posten as x, k (k)}<li>{x}</li>{/each}</ul>{/if}
              {#if p.naechster_schritt}<span class="small schritt"><strong>{t('ja.p.naechster')}</strong> {p.naechster_schritt}</span>{/if}</span>
            {#if p.stand !== 'geprueft' && ort(p.ort) && !gesperrt}<a class="btn" href={ort(p.ort)}>{t('ja.p.oeffnen')}</a>{/if}
          </li>
        {/each}
      </ul>
      <p class="small quiet">{t('ja.p.foot')}</p>
    {:else if schritt === 'buchungen'}
      {#if offen.length && !gesperrt}<p class="note">{t('ja.b.block')} <a href={`#${base}/vorbereiten`}>{t('ja.s.vorbereiten')}</a></p>{/if}
      <ul class="plain ab">
        {#each am.vorschlaege as x (x.schluessel)}
          {@const o = istOffen(x)}
          <li data-testid="ab-{x.schluessel}">
            <div class="ab-kopf">
              <button type="button" class="icon-btn tog" aria-expanded={o} aria-label={t('ja.b.toggle', { was: x.titel })} onclick={() => (auf[x.schluessel] = !o)}><Icon name={o ? 'down' : 'right'} size={14} /></button>
              <span class="ab-titel"><span class="quiet">{x.nr}</span> <span use:tip={x.norm}>{x.titel}</span></span>
              <span class="status" class:an={x.art === 'berechnet'} class:attn={x.art === 'markiert'}><span use:tip={t(`ja.b.art.${x.art}.tip` as Key)}>{t(`ja.b.art.${x.art}` as Key)}</span></span>
              <span class="num betrag">{x.zeilen.length ? geld(betrag(x)) : ''}</span>
              <span class="tun">
                {#if x.zustand === 'gebucht'}<span class="status an">{t('ja.b.gebucht')}</span>
                {:else if x.zustand === 'abgelehnt'}<span class="quiet">{t('ja.b.abgelehnt')}</span>
                {:else if gesperrt}<span class="quiet">–</span>
                {:else if x.zustand === 'ueberholt'}<button type="button" class="btn" onclick={() => tun(() => command('abschlussbuchung.anpassen', { jahr, schluessel: x.schluessel }), t('ja.b.done', { n: 1 }))}>{t('ja.b.anpassen')}</button>
                {:else if x.vorlaeufig && STEUERN.includes(x.schluessel) && x.zustand !== 'frage' && am.vorschlaege.some((y) => !STEUERN.includes(y.schluessel) && !UG.includes(y.schluessel) && y.art !== 'markiert' && !['gebucht', 'abgelehnt'].includes(y.zustand))}<span class="quiet" use:tip={t('ja.b.vorlaeufig.tip')}>{t('ja.b.vorlaeufig')}</span>
                {:else if UG.includes(x.schluessel) && x.zustand === 'vorgeschlagen' && !x.zeilen.length}<span class="quiet">{t('ja.b.ug.wartet')}</span>
                {:else if x.art !== 'markiert' && x.zustand === 'vorgeschlagen' && x.zeilen.length}<button type="button" class="btn" onclick={() => tun(() => command('abschlussbuchung.uebernehmen', { jahr, schluessel: x.schluessel }), t('ja.b.done', { n: 1 }))}>{t('ja.b.uebernehmen')}</button>{/if}
              </span>
            </div>
            {#if o}
              <div class="ab-mehr">
                {#if x.zustand === 'ueberholt' && x.differenz != null}<p class="note attn">{t('ja.b.ueberholt', { diff: geld(x.differenz) })}</p>{/if}
                {#if x.rechnung.length}<ul class="plain rechnung">{#each x.rechnung as r (r)}<li>{r}</li>{/each}</ul>{/if}
                {#each x.markierungen as m (m)}<p class="small"><span class="mark">{t('ja.m.label')}:</span> {t(`ja.m.${m}` as Key)}</p>{/each}
                {#if x.eingabe && !gesperrt && x.zustand !== 'gebucht'}
                  <form class="inline-form" onsubmit={(e) => (e.preventDefault(), angeben(x))}>
                    <div class="field">
                      <label for="in-{x.schluessel}">{t('ja.b.eingabe', { was: x.eingabe })}</label>
                      <input id="in-{x.schluessel}" inputmode="decimal" bind:value={eingabe[x.schluessel]} required={x.frage?.vorschlag == null} placeholder={x.frage?.feld === 'prozent' ? '400' : x.frage?.vorschlag != null ? geld(String(x.frage.vorschlag)) : '0,00'} aria-label={x.frage?.feld === 'prozent' ? t('ja.b.hebesatz') : t('ja.b.betrag')} />
                    </div>
                    <button class="btn">{t('ja.b.angeben')}</button>
                  </form>
                {/if}
                {#if x.art === 'gefragt' && !STEUERN.includes(x.schluessel) && !gesperrt && !['gebucht', 'abgelehnt'].includes(x.zustand)}
                  <p><button type="button" class="link-btn" use:tip={t('ja.b.verwerfen.tip')} onclick={() => angabe(`verzicht_${x.schluessel}`, { verzicht: true })}>{t('ja.b.verwerfen')}</button></p>
                {/if}
                {#if x.zeilen.length}
                  <p class="small">{t('ja.b.konten')} {x.zeilen.map((z) => `${kname(z.konto)} ${t(z.seite === 'soll' ? 'ja.b.soll' : 'ja.b.haben')} ${geld(z.betrag)}`).join(' · ')}</p>
                {/if}
                {#if ['abschreibung', 'gwg', 'sammelposten'].includes(x.schluessel)}<p class="small">{t('ja.b.anlagen')} <a href={`#/auswertungen/anlagen?jahr=${jahr}`}>{t('av.titel')}</a>.</p>{/if}
              </div>
            {/if}
          </li>
        {/each}
      </ul>
      {#if !gesperrt}
        <div class="actions left cta">
          <button type="button" class="btn primary" disabled={!berechnete.length} onclick={() => tun(() => command('abschlussbuchung.uebernehmen', { jahr }), t('ja.b.done', { n: berechnete.length }))}>{t('ja.b.alle', { n: berechnete.length })}</button>
          <span class="small quiet">{fertig('buchungen') ? t('ja.b.fertig') : t('ja.b.alle.line')}</span>
        </div>
      {/if}
    {:else if schritt === 'bilanz'}
      <div class="wahl">
        <div class="seg" role="group" aria-label={t('ja.form')}>
          {#each ['kleinst', 'klein'] as f (f)}<button type="button" class="btn" aria-pressed={(form || ja?.werte.form) === f} onclick={() => (form = f as 'kleinst')}>{t(`ja.form.${f}` as Key)}</button>{/each}
        </div>
        {#if !gesperrt && offeneEintraege}
          <div class="seg" role="group" aria-label={t('ja.stand')}>
            <button type="button" class="btn" aria-pressed={vorschau} onclick={() => (vorschau = true)}>{t('ja.stand.vorschau')}</button>
            <button type="button" class="btn" aria-pressed={!vorschau} onclick={() => (vorschau = false)}>{t('ja.stand.gebucht')}</button>
          </div>
        {/if}
      </div>
      {#if ja}
        {#if ja.werte.vorschau}<p class="note" data-testid="vorschau">{t('ja.vorschau')}</p>{/if}
        {@const aktiva = ja.werte.aktiva as K[]}
        {@const passiva = ja.werte.passiva as K[]}
        <div class="seiten">
          <div><Baum knoten={aktiva.map(baum)} {cols} bind:auf={baumAuf} titel={t('ja.aktiva')} {kontoHref} fuss={{ label: t('ja.summe_aktiva'), wert: summe(aktiva), vergleich: summeV(aktiva) }} /></div>
          <div><Baum knoten={passiva.map(baum)} {cols} bind:auf={baumAuf} titel={t('ja.passiva')} {kontoHref} fuss={{ label: t('ja.summe_passiva'), wert: summe(passiva), vergleich: summeV(passiva) }} /></div>
        </div>
        <div class="guv">
          <Baum knoten={(ja.werte.guv as K[]).map(baum)} cols={[String(jahr), String(jahr - 1)]} bind:auf={baumAuf} titel={t('ja.guv')} {kontoHref} />
        </div>
        <section class="block">
          <h2>{t('ja.proben')}</h2>
          <ul class="plain checks">
            {#each proben as [k, ok] (k)}<li><span class="status" class:an={ok} class:attn={!ok}>{t(ok ? 'ja.stimmt' : 'ja.stimmt.nicht')}</span><span>{t(`ja.probe.${k}` as Key)}</span></li>{/each}
          </ul>
        </section>
        <section class="block">
          <h2>{t('ja.vermerke')}</h2>
          <dl class="kv">
            <div><dt>{t('ja.v.kurz')}</dt><dd class="nw">{vermerk(verm.verbindlichkeiten_restlaufzeit_bis_ein_jahr)}</dd></div>
            <div><dt>{t('ja.v.lang')}</dt><dd class="nw">{vermerk(verm.verbindlichkeiten_restlaufzeit_ueber_ein_jahr)}</dd></div>
            <div><dt>{t('ja.v.gesellschafter')}</dt><dd class="nw">{vermerk(verm.gegenueber_gesellschaftern)}</dd></div>
            {#each [['haftungsverhaeltnisse', 'ja.v.haftung'], ['vorschuesse_geschaeftsfuehrer', 'ja.v.vorschuss']] as [k, l] (k)}
              <div>
                <dt>{t(l as Key)}</dt>
                <dd>
                  {vermerk(verm[k])}
                  {#if verm[k] == null && !gesperrt}
                    <span class="quiet small">· {t(`${l}.frage` as Key)}</span>
                    <button type="button" class="link-btn" onclick={() => angabe(k, { keine: true })}>{t('ja.v.keine.do')}</button>
                  {/if}
                </dd>
              </div>
            {/each}
          </dl>
        </section>
        <section class="block">
          <h2>{t('ja.auf')}</h2>
          {#if ja.gespeichert}
            <p data-testid="aufgestellt">{t('ja.auf.am', { datum: datum(ja.gespeichert.aufgestellt_am), version: ja.gespeichert.version })} · <span use:tip={t('ja.auf.hash.tip')}>{t('ja.auf.hash')}</span> <span class="mono small">{ja.gespeichert.hash.slice(0, 16)}</span></p>
            {#if ja.gespeichert.ueberholt}<p class="note attn">{t('ja.auf.ueberholt')}</p>{/if}
          {/if}
          {#if !gesperrt && (!ja.gespeichert || ja.gespeichert.ueberholt)}
            <p class="small quiet">{t('ja.auf.line')}</p>
            <div class="actions left">
              <button type="button" class="btn primary" onclick={() => tun(() => command('jahresabschluss.aufstellen', { jahr }), t('ja.auf.done'))}>{t('ja.auf')}</button>
            </div>
          {/if}
          {#if ja.gespeichert}<p><button type="button" class="btn" onclick={() => pdf().catch((e) => (aktionError = e))}><Icon name="runterladen" size={16} />{t('ja.pdf')}</button></p>{/if}
        </section>
      {/if}
    {:else if schritt === 'feststellen'}
      {#if !am.jahresabschluss}
        <p class="note">{t('ja.f.fehlt')}</p>
      {:else}
        <p class="note">{t('ja.f.vorlage')}: {t('ja.auf.am', { datum: datum(am.jahresabschluss.aufgestellt_am), version: am.jahresabschluss.version })}{#if ja}{' · '}{t('ja.f.jue', { betrag: geld(ja.werte.jahresergebnis), summe: geld(ja.werte.bilanzsumme) })}{/if}</p>
        {#if am.termine}<p><strong>{t('ja.frist')}:</strong> {datum(am.termine.feststellung)}</p>{/if}
        {#if am.feststellung}
          <p class="status an" data-testid="festgestellt">{t('ja.f.am', { datum: datum(am.feststellung) })}</p>
          {#if festErgebnis}<p>{t('ja.f.ergebnis', { verwendbar: geld(festErgebnis.verwendbar), vortrag: geld(festErgebnis.vortrag) })}</p>{/if}
        {:else if !gesperrt}
          <form class="form" onsubmit={feststellen}>
            <div class="field"><label for="f-tag">{t('ja.f.tag')}</label><input id="f-tag" type="date" bind:value={beschlussAm} required /></div>
            <fieldset>
              <legend>{t('ja.f.verwendung')}</legend>
              <p class="small quiet">{t('ja.f.verwendung.line')}</p>
              <div class="field"><label for="f-aus">{t('ja.f.ausschuettung')}</label><input id="f-aus" inputmode="decimal" bind:value={ausschuettung} placeholder="0,00" /></div>
              <div class="field"><label for="f-rl">{t('ja.f.ruecklage')}</label><input id="f-rl" inputmode="decimal" bind:value={ruecklage} placeholder="0,00" /></div>
              {#if c(ruecklage)}
                <div class="field">
                  <label for="f-rk"><span use:tip={t('ja.f.ruecklagenkonto.tip')}>{t('ja.f.ruecklagenkonto')}</span></label>
                  <select id="f-rk" bind:value={ruecklagenkonto} required>
                    <option value="" disabled>{t('ja.f.ruecklagenkonto.wahl')}</option>
                    {#each ruecklagenkonten as k (k.nummer)}<option value={k.nummer}>{k.nummer} {k.bezeichnung}</option>{/each}
                  </select>
                </div>
              {/if}
            </fieldset>
            {#if c(ausschuettung)}<p class="small"><span class="mark">{t('ja.m.label')}:</span> {t('ja.f.ausschuettung.hinweis')}</p>{/if}
            <div class="actions left"><button class="btn primary">{t('ja.f.do')}</button></div>
          </form>
        {/if}
      {/if}
    {:else if schritt === 'uebermitteln'}
      {#if am.termine}<p><strong>{t('ja.frist')}:</strong> {datum(am.termine.offenlegung)}</p>{/if}
      <dl class="kv">
        <div><dt>{t('ja.o.was')}</dt><dd>{t(kleinst ? 'ja.o.was.kleinst' : 'ja.o.was.klein')}</dd></div>
      </dl>
      {#if am.offenlegung}
        <p class="status an" data-testid="offengelegt">{t('ja.o.am', { datum: datum(am.offenlegung) })}</p>
      {:else if !am.feststellung}
        <p class="note">{t('ja.o.fehlt')}</p>
      {:else if !gesperrt}
        <ol class="steps">
          {#each [1, 2, 3, 4] as i (i)}<li>{t(`ja.o.s${i}` as Key, { weg: weg ? t(`ja.o.${weg}` as Key) : `${t('ja.o.veroeffentlichung')}${kleinst ? ' / ' + t('ja.o.hinterlegung') : ''}` })}</li>{/each}
        </ol>
        <form class="form" onsubmit={(e) => (e.preventDefault(), tun(() => command('jahresabschluss.offenlegung_vermerken', { jahr, weg: weg as 'hinterlegung', am: offenAm }), t('ja.o.done')))}>
          <fieldset>
            <legend>{t('ja.o.weg')}</legend>
            {#each kleinst ? ['hinterlegung', 'veroeffentlichung'] : ['veroeffentlichung'] as w (w)}
              <label class="check"><input type="radio" name="weg" value={w} bind:group={weg} /> <span><span use:tip={t(`ja.o.${w}.tip` as Key)}>{t(`ja.o.${w}` as Key)}</span></span></label>
            {/each}
          </fieldset>
          <div class="field"><label for="o-tag">{t('ja.o.tag')}</label><input id="o-tag" type="date" bind:value={offenAm} required /></div>
          <div class="actions left"><button class="btn primary" disabled={!weg}>{t('ja.o.do')}</button></div>
        </form>
      {/if}
    {:else if schritt === 'jahreswechsel'}
      <section class="block first">
        <h2>{t('jw.pruef')}</h2>
        <ul class="plain checks">
          {#each vorBlock as x (x.schritt)}
            <li><span class="status" class:an={x.zustand === 'erledigt'} class:attn={x.zustand !== 'erledigt'}>{t(x.zustand === 'erledigt' ? 'ja.p.geprueft' : 'ja.p.offen')}</span><span>{t('jw.p.schritt', { schritt: t(`ja.s.${x.schritt}` as Key), text: x.text })}</span>{#if x.zustand !== 'erledigt'}<a class="btn" href={`#${base}/${x.schritt}`}>{t('ja.p.oeffnen')}</a>{/if}</li>
          {/each}
          {#if sv}<li><span class="status" class:an={sv.summe_soll === sv.summe_haben} class:attn={sv.summe_soll !== sv.summe_haben}>{t(sv.summe_soll === sv.summe_haben ? 'ja.p.geprueft' : 'ja.p.offen')}</span><span>{t('jw.p.vortrag', { soll: geld(sv.summe_soll), haben: geld(sv.summe_haben) })}</span></li>{/if}
        </ul>
        <p class="small quiet">{t('jw.p.hinweis')}</p>
      </section>

      <section class="block">
        <h2>{t('jw.fest', { jahr })} {#if gesperrt}<span class="status an">{t('jw.fest.am')}</span>{/if}</h2>
        <p>{t('jw.fest.line', { jahr })}</p>
        {#if am.bestaetigung}
          <div class="note" data-testid="fest-bestaetigung">
            <p><strong>{t('jw.fest.bestaetigt')}</strong> {t('jw.fest.bestaetigt.grund', { grund: am.bestaetigung.grund })}</p>
            <ul class="posten">{#each am.bestaetigung.pruefungen as x, i (i)}<li>{x}</li>{/each}</ul>
          </div>
        {:else if offen.length && !gesperrt && !berichtigung}
          <p class="note">{t('jw.fest.offen', { n: offen.length })}</p>
        {/if}
        {#if !gesperrt && !berichtigung}
          <div class="actions left">
            <button type="button" class="btn primary" disabled={!kannFest} onclick={() => (frage = true)}>{t('jw.fest.do', { jahr })}</button>
            <span class="small quiet">{t('jw.fest.mensch')}</span>
          </div>
        {/if}
      </section>

      {#if sv}
        <section class="block">
          <h2><span use:tip={t('jw.eb.tip')}>{t('jw.eb', { datum: datum(sv.eroeffnung) })}</span> <span class="status" class:an={!sv.vorlaeufig}>{#if sv.vorlaeufig}<span use:tip={t('jw.eb.vorlaeufig.tip')}>{t('jw.eb.vorlaeufig')}</span>{:else}{t('jw.eb.gebucht')}{/if}</span></h2>
          <div class="table">
            <table aria-label={t('jw.eb', { datum: datum(sv.eroeffnung) })} data-testid="saldenvortrag">
              <thead><tr><th scope="col">{t('jw.eb.konto')}</th><th scope="col" class="num">{t('ja.b.soll')}</th><th scope="col" class="num">{t('ja.b.haben')}</th></tr></thead>
              <tbody>
                {#each sv.zeilen as z (z.konto)}
                  {@const n = c(z.saldo) ?? 0}
                  <tr>
                    <td class="first">{kname(z.konto)}</td>
                    <td class="num" class:amount={n > 0}>{#if n > 0}<span class="m-lab">{t('ja.b.soll')}:&nbsp;</span>{geld(n)}{/if}</td>
                    <td class="num" class:amount={n < 0}>{#if n < 0}<span class="m-lab">{t('ja.b.haben')}:&nbsp;</span>{geld(-n)}{/if}</td>
                  </tr>
                {/each}
              </tbody>
              <tfoot><tr class="summe"><td>{t('av.summe')}</td><td class="num">{geld(sv.summe_soll)}</td><td class="num">{geld(sv.summe_haben)}</td></tr></tfoot>
            </table>
          </div>
        </section>
      {/if}

      <section class="block">
        <h2><Glosse text={t('jw.b')} /></h2>
        <p>{t('jw.b.line')}</p>
        {#if berichtigung}
          <p class="note attn">{t('jw.b.laeuft')}</p>
          <ol class="steps">{#each [1, 2, 3, 4] as i (i)}<li>{t(`jw.b.f${i}` as Key)}</li>{/each}</ol>
          <div class="actions left">
            <button
              type="button"
              class="btn primary"
              onclick={async () => {
                const r = (await tun(() => command('jahr.berichtigung_abschliessen', { jahr }), t('jw.b.ende.done'))) as { berichtigung_noetig?: unknown[]; meldungen?: unknown[] } | undefined
                if (r) noetig = (r.berichtigung_noetig ?? []).map(meldungText).filter(Boolean)
              }}>{t('jw.b.ende')}</button>
          </div>
        {:else if gesperrt}
          {#if noetig.length}<p class="note attn">{t('jw.b.noetig')} {noetig.join(', ')}</p>{/if}
          <form class="inline-form" onsubmit={(e) => (e.preventDefault(), tun(() => command('jahr.berichtigung_beginnen', { jahr, grund: grund.trim() }), t('jw.b.done')))}>
            <div class="field"><label for="b-grund">{t('jw.b.grund')}</label><input id="b-grund" bind:value={grund} required autocomplete="off" placeholder={t('jw.b.grund.ph')} /></div>
            <button class="btn" disabled={!grund.trim()}>{t('jw.b.do')}</button>
          </form>
        {:else}
          <p class="small quiet">{t('jw.b.vorher')}</p>
        {/if}
      </section>

      <section class="block">
        <h2><span use:tip={t('jw.a.tip')}>{t('jw.a')}</span></h2>
        <dl class="kv">
          {#each am.aufbewahrung as x (x.art)}<div><dt><span use:tip={x.norm}>{t(`jw.a.${x.art}` as Key)}</span></dt><dd>{t('jw.a.bis', { n: x.jahre ?? '', datum: datum(x.bis) })}</dd></div>{/each}
        </dl>
      </section>
    {/if}

    {#if schritt !== 'uebersicht'}
      {@const i = SCHRITTE.indexOf(schritt)}
      <p class="weiter">
        {#if i > 0}<a class="btn" href={`#${base}/${SCHRITTE[i - 1]}`}><Icon name="back" size={14} />{t(`ja.s.${SCHRITTE[i - 1]}` as Key)}</a>{:else}<a class="btn" href={`#${base}`}><Icon name="back" size={14} />{t('ja.s.uebersicht')}</a>{/if}
        {#if i < SCHRITTE.length - 1}<a class="btn" href={`#${base}/${SCHRITTE[i + 1]}`}>{t(`ja.s.${SCHRITTE[i + 1]}` as Key)}<Icon name="right" size={14} /></a>{/if}
      </p>
    {/if}
  {:else if !error}
    <p class="quiet" role="status" data-testid="ja-laedt">{t('au.laedt')}</p>
  {/if}
</section>

<Confirm bind:open={frage} title={t('jw.fest.q', { jahr })} action={t('jw.fest.do', { jahr })} disabled={offen.length > 0 && (!bestaetigt || !festGrund.trim())} onconfirm={async () => {
  const r = await command('jahr.festschreiben', offen.length ? { jahr, bestaetigt, grund: festGrund.trim() } : { jahr })
  warn = r.warnungen
  toast(t('jw.fest.done', { jahr }))
  neu++
}}>
  <p>{t('jw.fest.q.line', { next: datum(`${jahr + 1}-01-01`) })}</p>
  {#if offen.length}
    <p class="note attn">{t('jw.fest.offen', { n: offen.length })}</p>
    <ul class="posten">{#each offen as p, i (i)}<li>{p.text}</li>{/each}</ul>
    <label class="check"><input type="checkbox" bind:checked={bestaetigt} data-testid="fest-bestaetigt" /> <span>{t('jw.fest.bestaetigen')}</span></label>
    <div class="field"><label for="fest-grund">{t('jw.fest.grund')}</label><textarea id="fest-grund" rows="2" bind:value={festGrund} placeholder={t('jw.fest.grund.ph')}></textarea></div>
  {/if}
</Confirm>

{#if chain.length}
  {#key chain.join('/')}<Drill base={`${base}/bilanz`} titel={t('ja.s.bilanz')} {chain} />{/key}
{/if}

<style>
  .schritt {
    display: block;
    margin-top: var(--s1);
  }
  .posten {
    margin: var(--s1) 0 0;
    padding-left: 1.2em;
  }
  .m-lab {
    display: none;
  }
  .jahre {
    display: flex;
    gap: var(--s2);
  }
  .fortschritt {
    height: 3px;
    background: var(--line);
    margin-top: var(--s4);
  }
  .fortschritt span {
    display: block;
    height: 100%;
    background: var(--accent);
  }
  @media (min-width: 761px) {
    .schritte {
      flex-wrap: wrap;
    }
  }
  .schritte a {
    display: inline-flex;
    align-items: center;
    gap: var(--s2);
  }
  .nr {
    display: inline-grid;
    place-items: center;
    width: 20px;
    height: 20px;
    border-radius: 50%;
    box-shadow: inset 0 0 0 1.5px var(--dot);
    font-size: var(--fs-xs);
  }
  .nr.ok {
    background: var(--accent);
    box-shadow: none;
    color: var(--accent-ink, var(--bg));
  }
  .lead {
    display: flex;
    flex-wrap: wrap;
    justify-content: space-between;
    gap: var(--s1) var(--s4);
    margin: var(--s4) 0 var(--s5);
  }
  .block {
    margin-top: var(--s6);
  }
  .block.first {
    margin-top: 0;
  }
  .num {
    text-align: right;
  }
  .achse > li,
  .checks > li {
    display: grid;
    grid-template-columns: 8rem minmax(0, 1fr) auto;
    gap: var(--s1) var(--s4);
    align-items: baseline;
    padding: var(--s2) 0;
    border-bottom: var(--hairline);
  }
  .achse > li.done strong {
    font-weight: var(--fw-regular);
    color: var(--ink-2);
  }
  .frage {
    margin-top: var(--s4);
    padding: var(--s3) var(--s4);
    border-left: 3px solid var(--attn);
    background: var(--chrome);
  }
  .frage h3 {
    margin-top: 0;
  }
  .inline-form {
    display: flex;
    flex-wrap: wrap;
    align-items: flex-end;
    gap: var(--s3);
  }
  .inline-form .field {
    margin: 0;
    flex: 1 1 16rem;
  }
  .ab > li {
    border-bottom: var(--hairline);
  }
  .ab-kopf {
    display: grid;
    grid-template-columns: 32px minmax(0, 1fr) 10rem 8rem 9rem;
    gap: var(--s1) var(--s3);
    align-items: center;
    min-height: 52px;
  }
  .ab-titel {
    font-weight: var(--fw-semibold);
  }
  .betrag {
    font-weight: var(--fw-semibold);
  }
  .tun {
    text-align: right;
  }
  .ab-mehr {
    display: grid;
    gap: var(--s2);
    padding: 0 0 var(--s4) calc(32px + var(--s3));
    max-width: 820px;
  }
  .rechnung li {
    font-size: var(--fs-sm);
    padding: 2px 0;
  }
  .cta {
    margin-top: var(--s5);
  }
  .wahl {
    display: flex;
    flex-wrap: wrap;
    gap: var(--s3) var(--s5);
    margin-bottom: var(--s4);
  }
  .seg {
    display: flex;
    flex-wrap: wrap;
    gap: var(--s1);
  }
  .seg .btn[aria-pressed='true'] {
    background: var(--ink);
    color: var(--bg);
  }
  .seiten {
    display: grid;
    gap: var(--s5);
  }
  @media (min-width: 1280px) {
    .seiten {
      grid-template-columns: minmax(0, 1fr) minmax(0, 1fr);
      align-items: start;
    }
  }
  /* full width, aligned with Aktiva and Passiva above */
  .guv {
    margin-top: var(--s6);
  }
  .steps {
    display: grid;
    gap: var(--s2);
    padding-left: var(--s5);
  }
  .weiter {
    display: flex;
    flex-wrap: wrap;
    justify-content: space-between;
    gap: var(--s3);
    margin-top: var(--s7, 48px);
    padding-top: var(--s4);
    border-top: var(--hairline);
  }
  .weiter .btn {
    gap: var(--s1);
  }
  @media (max-width: 760px) {
    .m-lab {
      display: inline;
    }
    .achse > li,
    .checks > li {
      grid-template-columns: minmax(0, 1fr) auto;
    }
    .achse > li > :nth-child(2),
    .checks > li > :nth-child(2) {
      grid-column: 1 / -1;
      grid-row: 2;
    }
    .ab-kopf {
      grid-template-columns: 32px minmax(0, 1fr) auto;
      gap: 2px var(--s2);
    }
    .ab-kopf > .status {
      grid-column: 2;
      grid-row: 2;
    }
    .ab-kopf > .betrag {
      grid-column: 3;
      grid-row: 1;
    }
    .ab-kopf > .tun {
      grid-column: 3;
      grid-row: 2;
    }
    .ab-mehr {
      padding-left: 0;
    }
  }
  /* an amount never breaks before its € (phone width) */
  .nw {
    white-space: nowrap;
  }
</style>
