<script lang="ts">
  // Eingang: the queue of Vorgänge with state, one line, amount and the next step per row.
  // "Beleg hochladen" leads to the scanning view. A Vorgang opens as a sheet below the queue and
  // closes back to it with its filters; `neu` is the capture form, `import` the bank file import,
  // `einstellungen` the duplicates (the mapping profiles live under Konto > Automatisierung > Schnittstellen > Bankkonto). The tab "Zahlungen" is Zahlungen.svelte.
  // Vorschläge can be selected (one by one or all of the page shown) and booked together, each as
  // proposed; questions one answer fits stand above the queue.
  import Glosse from '../lib/Glosse.svelte'
  import { command, query, type Schemas } from '../lib/api'
  import { untrack } from 'svelte'
  import { t, datum } from '../lib/i18n.svelte'
  import { seg, route, href, setQuery } from '../lib/router.svelte'
  import { toast } from '../lib/toast.svelte'
  import { liste } from '../lib/liste'
  import { sammeln, type Ergebnis, type Nicht, type Posten } from '../lib/sammeln'
  import Sammelergebnis from '../lib/Sammelergebnis.svelte'
  import Fragengruppen from '../lib/Fragengruppen.svelte'
  import { geld, zurueck, dorthin, kategorien } from '../lib/buch'
  import { zaehlen, inhaber } from '../lib/app.svelte'
  import type { Key } from '../lib/strings'
  import Table, { type Col, type ListParams } from '../lib/Table.svelte'
  import Naechster from '../lib/Naechster.svelte'
  import Sheet from '../lib/Sheet.svelte'
  import Refusal from '../lib/Refusal.svelte'
  import Icon from '../lib/Icon.svelte'
  import Import from './Import.svelte'
  import Vorgang from './Vorgang.svelte'
  import Erfassen from './Erfassen.svelte'
  import Rechnungsbesitz from '../lib/Rechnungsbesitz.svelte'
  import Bereinigen from './Bereinigen.svelte'

  type Z = Schemas['Vorgangszeile']
  const s = $derived(seg())
  const ZUSTAENDE = ['neu', 'gelesen', 'vorgeschlagen', 'rueckfrage', 'gebucht', 'erledigt_ohne_buchung']
  const QUELLEN = ['upload', 'email', 'bank', 'api', 'created']
  const schritt = (z: Z) => (typeof z.next_step === 'string' ? z.next_step : (z.next_step as { code: string }).code)
  let kats = $state<Schemas['Kategorie'][]>([])
  kategorien().then((k) => (kats = k), () => {})
  const kat = (k: string | null | undefined) => (k ? (kats.find((x) => x.schluessel === k)?.satz ?? k) : '')
  const cols = $derived<Col<Z>[]>([
    { key: 'zeile', label: t('eingang.was'), value: (z) => z.zeile },
    { key: 'category', label: t('eingang.kategorie'), combo: true, options: kats.map((k) => [k.schluessel, k.satz] as [string, string]), value: (z) => kat(z.category) },
    { key: 'source', label: t('eingang.quelle'), options: QUELLEN.map((x) => [x, t(`eingang.quelle.${x}` as Key)]), value: (z) => (z.quelle ? t(`eingang.quelle.${z.quelle}` as Key) : '') },
    { key: 'amount', label: t('eingang.betrag'), sort: true, num: true, value: (z) => geld(z.amount, z.currency) },
    { key: 'state', label: t('eingang.stand'), sort: true, options: ZUSTAENDE.map((x) => [x, t(`zustand.${x}` as Key)]), value: (z) => t(`zustand.${z.state}` as Key) },
    { key: 'created_at', label: t('eingang.eingegangen'), sort: true, date: true, value: (z) => datum(z.created_at) },
  ])
  // Several at once: the Vorschläge of the filtered list over all its pages are known (to keep a choice
  // across pages and drop one that changed), but "select all" takes only those of the page shown: a
  // person never books a row they have not seen (#49). Each is booked as it is proposed, on its own
  // (command.batch), and what did not run is listed.
  let vorschlaege = $state<Z[]>([])
  let wahl = $state<string[]>([])
  let aufSeite = $state<string[]>([])
  const gewaehlt = $derived(vorschlaege.filter((z) => wahl.includes(z.case_id)))
  const euro = $derived(gewaehlt.filter((z) => z.amount != null && (!z.currency || z.currency === 'EUR')))
  const summe = $derived(euro.reduce((c, z) => c + Math.round(Number(z.amount) * 100), 0) / 100)
  const seiteGewaehlt = $derived(aufSeite.length > 0 && aufSeite.every((id) => wahl.includes(id)))
  const anderswo = $derived(gewaehlt.filter((z) => !aufSeite.includes(z.case_id)).length)
  const nurVorschlaege = $derived(route.query['f.state'] === 'vorgeschlagen')
  let bucht = $state(false)
  let ergebnis = $state<Ergebnis | null>(null)
  let bulkFehler = $state<unknown>(null)
  let runde = 0
  let gefiltert = ''
  async function vorschlaegeLaden(p: ListParams) {
    const n = ++runde
    // Another filter is another list: what was chosen in the one before is chosen no more.
    const f = JSON.stringify([p.q, p.von, p.bis, p.filter])
    if (f !== gefiltert) {
      wahl = []
      vorschlaege = []
    }
    gefiltert = f
    const zustand = p.filter?.state
    const stand = Array.isArray(zustand) ? zustand : zustand ? [zustand] : []
    const alle: Z[] = []
    if (!stand.length || stand.includes('vorgeschlagen')) {
      for (let seite = 1; ; seite++) {
        const r = await liste<Z>('inbox.list', { ...p, filter: { ...p.filter, state: ['vorgeschlagen'] }, seite, pro: 500 })
        alle.push(...r.rows)
        if (!r.rows.length || alle.length >= r.gefiltert) break
      }
    }
    if (n !== runde) return
    // A proposal that changed since it was chosen is chosen no more.
    const vorher = new Map(vorschlaege.map((z) => [z.case_id, z.seen]))
    vorschlaege = alle
    wahl = wahl.filter((id) => alle.some((z) => z.case_id === id && z.seen === vorher.get(id)))
  }
  function fertig(e: Ergebnis) {
    ergebnis = e
    zaehlen()
    reload++
  }
  async function buchenGewaehlt() {
    bucht = true
    bulkFehler = null
    ergebnis = null
    try {
      const zeilen = [...gewaehlt]
      const posten: Posten[] = []
      const geaendert: Nicht[] = []
      for (let i = 0; i < zeilen.length; i += 6) {
        const v = await Promise.all(zeilen.slice(i, i + 6).map((z) => query('case.get', { case_id: z.case_id })))
        v.forEach((x, k) => {
          const z = zeilen[i + k]
          const href = `#/eingang/${z.case_id}`
          // Bound to what the list showed (seen): a proposal changed since is listed, not booked.
          if (x.proposal && z.seen) posten.push({ name: z.zeile, href, seen: z.seen, payload: { ...x.proposal.erfassung, case_id: z.case_id } })
          else geaendert.push({ name: z.zeile, href, grund: t('sammel.geaendert') })
        })
      }
      const e = await sammeln('buchung.record', posten)
      wahl = []
      fertig({ ...e, von: zeilen.length, nicht: [...e.nicht, ...geaendert] })
    } catch (e) {
      bulkFehler = e
    } finally {
      bucht = false
    }
  }
  let anzahl = $state<number | null>(null)
  let reload = $state(0)
  const offen = (id: string) => href(`/eingang/${id}`, route.query)
  const schliessen = $derived(zurueck('/eingang'))
  $effect(() => {
    // Back from a sheet: the queue shows what changed there.
    if (!s[1]) untrack(() => reload++)
  })
  // Questions left open on booked cases: the Inhaber's entry to their repair, only when it would close one.
  let bereinigbar = $state(0)
  $effect(() => {
    if (!s[1] && inhaber())
      query('question.count_booked_open', {}).then(
        (r) => (bereinigbar = r.kinds.filter((k) => k.withdrawn).reduce((n, k) => n + k.count, 0)),
        () => (bereinigbar = 0),
      )
  })

  // Eingang > Einstellungen: the duplicates setting and "Rechnungen liegen mir in der Regel am
  // Rechnungsdatum vor", whose one-time notice stands above the queue once it gave a Beleg its day.
  let einst = $state<Schemas['EingangEinstellungen'] | null>(null)
  const dubletten = $derived(einst?.dubletten ?? null)
  let error = $state<unknown>(null)
  $effect(() => {
    void reload
    if (!s[1] || s[1] === 'einstellungen') query('inbox.settings', {}).then((r) => (einst = r), (e) => (error = e))
  })
  async function setzen(p: Schemas['EingangEinstellungenSetzen'], still = false) {
    error = null
    try {
      einst = await command('inbox.set_settings', p)
      if (!still) toast(t('toast.gespeichert'))
    } catch (e) {
      error = e
    }
  }
</script>

<section class="page">
  <div class="page-head">
    <h1>{t('nav.eingang')}</h1>
    <div class="actions">
      <a class="btn" href="#/eingang/einstellungen">{t('inbox.settings')}</a>
      <a class="btn" href={dorthin('/eingang/import')}>{t('import.titel')}</a>
      <a class="btn primary" href="#/startseite/scannen"><Icon name="hochladen" size={18} />{t('eingang.hochladen')}</a>
    </div>
  </div>
  {#if anzahl === 0 && !Object.keys(route.query).length}
    <Naechster text={t('eingang.leer')} action={t('eingang.hochladen')} href="#/startseite/scannen" />
  {/if}
  {#if einst?.invoice_held_notice}
    <div class="naechster" role="note" data-testid="besitz-hinweis">
      <p>{t('besitz.hinweis')}</p>
      <div class="actions left">
        <a class="btn" href="#/eingang/einstellungen">{t('besitz.hinweis.einstellung')}</a>
        <button type="button" class="btn primary" onclick={() => setzen({ invoice_held_notice_seen: true }, true)}>{t('besitz.hinweis.ok')}</button>
      </div>
    </div>
  {/if}
  {#if bereinigbar && inhaber()}
    <p class="note" data-testid="bereinigen-hinweis">{t('bereinigen.hinweis', { n: bereinigbar })} <a href="#/eingang/bereinigen">{t('bereinigen.oeffnen')}</a></p>
  {/if}
  <Rechnungsbesitz {reload} geaendert={() => reload++} />
  {#if ergebnis}<Sammelergebnis e={ergebnis} zu={() => (ergebnis = null)} neu={fertig} />{/if}
  <Fragengruppen {reload} {fertig} />
  {#if vorschlaege.length}
    <div class="auswahl" role="group" aria-label={t('eingang.bulk.label')}>
      {#if aufSeite.length}
        <label class="check"><input type="checkbox" disabled={bucht} checked={seiteGewaehlt} onchange={() => (wahl = seiteGewaehlt ? wahl.filter((id) => !aufSeite.includes(id)) : [...new Set([...wahl, ...aufSeite])])} /> {t('sammel.alle', { n: aufSeite.length })}</label>
      {/if}
      {#if !nurVorschlaege && vorschlaege.length > aufSeite.length}
        <button type="button" class="link-btn" onclick={() => setQuery({ 'f.state': 'vorgeschlagen', seite: undefined })}>{t('sammel.zeigen', { n: vorschlaege.length })}</button>
      {/if}
      {#if gewaehlt.length}
        <strong role="status">{t('sammel.was', { n: gewaehlt.length, summe: geld(summe.toFixed(2)) })}{#if euro.length < gewaehlt.length} {t('sammel.ohne', { n: gewaehlt.length - euro.length })}{/if}{#if anderswo} {t('sammel.anderswo', { n: anderswo })}{/if}</strong>
        <button type="button" class="btn primary" disabled={bucht} onclick={buchenGewaehlt}>{bucht ? t('sammel.laeuft') : t('eingang.bulk.buchen')}</button>
        <button type="button" class="link-btn" disabled={bucht} onclick={() => (wahl = [])}>{t('eingang.bulk.leeren')}</button>
      {/if}
    </div>
  {/if}
  <Refusal error={bulkFehler} />
  <Table label={t('nav.eingang')} columns={cols} liste="inbox.list" csv="eingang.csv" {reload} onpage={(p, params) => ((anzahl = p.gesamt), (aufSeite = p.rows.filter((z) => z.state === 'vorgeschlagen').map((z) => z.case_id)), vorschlaegeLaden(params).catch((e) => (bulkFehler = e)))}>
    {#snippet cell(z, c)}
      {#if c.key === 'zeile'}{#if z.state === 'vorgeschlagen'}<input class="wahl" type="checkbox" disabled={bucht} aria-label={t('eingang.bulk.eine', { was: z.zeile })} bind:group={wahl} value={z.case_id} />{/if}<a href={offen(z.case_id)}>{z.zeile}</a>
      {:else if c.key === 'amount'}<span class="betrag">{c.value(z)}</span>
      {:else if c.key === 'state'}<span class="status" class:attn={z.state === 'rueckfrage'} class:an={z.state === 'vorgeschlagen' || z.state === 'gelesen'}><Glosse text={c.value(z)} /></span>
      {:else}<Glosse text={c.value(z)} />{/if}
    {/snippet}
    {#snippet actions(z)}
      {#if schritt(z) !== 'keiner'}<a class="btn" href={offen(z.case_id)}>{t(`schritt.${schritt(z)}` as Key)}<span class="sr"> {z.zeile}</span></a>{/if}
    {/snippet}
  </Table>
</section>

{#if s[1] === 'einstellungen'}
  <Sheet title={t('inbox.settings')} close="#/eingang" trail={[[t('nav.eingang'), '#/eingang']]}>
    <fieldset class="choice">
      <legend>{t('dubletten.frage')}</legend>
      {#each ['ablehnen', 'zulassen'] as const as d (d)}
        <label class="option" class:on={dubletten === d}>
          <input type="radio" name="dubletten" value={d} checked={dubletten === d} onchange={() => setzen({ dubletten: d })} />
          <span><span class="option-label">{t(`dubletten.${d}`)}</span><span class="quiet">{t(`dubletten.${d}.zeile`)}</span></span>
        </label>
      {/each}
      <p class="quiet">{t('dubletten.gilt')}</p>
    </fieldset>
    {#if einst}
      <label class="option" class:on={einst.invoice_held_from_invoice_date}>
        <input type="checkbox" checked={einst.invoice_held_from_invoice_date} onchange={(e) => setzen({ invoice_held_from_invoice_date: e.currentTarget.checked })} />
        <span><span class="option-label">{t('besitz.standard')}</span><span class="quiet">{t('besitz.standard.zeile')}</span></span>
      </label>
    {/if}
    <Refusal {error} />
  </Sheet>
{:else if s[1] === 'import'}
  <Import />
{:else if s[1] === 'bereinigen' && inhaber()}
  <Bereinigen close="#/eingang" />
{:else if s[1] === 'neu'}
  {#key route.query.beleg}<Erfassen />{/key}
{:else if s[1]}
  {#key s[1]}<Vorgang vorgangId={s[1]} close={schliessen} trail={[[t('nav.eingang'), schliessen]]} />{/key}
{/if}

<style>
  /* One width for the row actions, so the column reads as a column. */
  section :global(td .btn) {
    min-width: 6.5rem;
    text-align: center;
  }
  .auswahl {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--s2) var(--s4);
    margin-bottom: var(--s3);
  }
  .wahl {
    margin-right: var(--s2);
    vertical-align: middle;
  }
</style>
