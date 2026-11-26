<script lang="ts">
  import Glosse from '../lib/Glosse.svelte'
  // Belege: every Beleg in the shared table with "Originaldateien (ZIP)" in the export menu; the
  // tab "Ohne Buchung" says why these are open and offers per row "Buchen", "Zu einer Buchung
  // hinzufügen" and "Nicht relevant". A Beleg opens as a sheet below its tab. A Mandant "Privat"
  // has the list and the Beleg with its original only.
  import { reiter } from '../lib/reiter'
  import { untrack } from 'svelte'
  import { command, datei, type Schemas } from '../lib/api'
  import { privat, zaehlen } from '../lib/app.svelte'
  import { t, datum } from '../lib/i18n.svelte'
  import { seg, route, href, setQuery } from '../lib/router.svelte'
  import { toast } from '../lib/toast.svelte'
  import { speichern, liste as alle } from '../lib/liste'
  import { heute } from '../lib/mandant'
  import { geld, zurueck } from '../lib/buch'
  import type { Key } from '../lib/strings'
  import Table, { type Col } from '../lib/Table.svelte'
  import NichtRelevant from '../lib/NichtRelevant.svelte'
  import Zuordnen from '../lib/Zuordnen.svelte'
  import Icon from '../lib/Icon.svelte'
  import Vorgang from './Vorgang.svelte'

  type B = Schemas['Belegzeile']
  const s = $derived(seg())
  const tab = $derived(s[1] === 'ohne-buchung' ? 'ohne-buchung' : 'alle')
  const STATUS = ['gebucht', 'ohne_buchung', 'erledigt', 'abgelegt']
  const ZAHLUNG = ['bezahlt', 'teilweise', 'offen']
  const ARTEN = ['rechnung', 'kleinbetragsrechnung', 'fahrausweis', 'vertrag', 'sonstiges', 'eigenbeleg']
  const name = (b: B) => b.aussteller || t('beleg.nummer', { n: b.nummer })
  const cols = $derived<Col<B>[]>([
    { key: 'nummer', label: t('belege.beleg'), sort: true, value: name },
    ...(tab === 'ohne-buchung'
      ? [{ key: 'warum_offen', label: t('belege.warum'), value: (b: B) => (b.warum_offen ? t(`warum.${b.warum_offen}` as Key) : '') }]
      : [
          { key: 'belegart', label: t('belege.art'), options: ARTEN.map((a) => [a, t(`belegart.${a}` as Key)] as [string, string]), value: (b: B) => (b.belegart ? t(`belegart.${b.belegart}` as Key) : '') },
          ...(privat() ? [] : [{ key: 'status', label: t('belege.status'), options: STATUS.map((x) => [x, t(`belegstatus.${x}` as Key)] as [string, string]), value: (b: B) => t(`belegstatus.${b.status}` as Key) }]),
        ]),
    { key: 'belegdatum', label: t('beleg.feld.belegdatum'), sort: true, value: (b: B) => datum(b.belegdatum) },
    { key: 'eingang_am', label: t('belege.eingang'), sort: true, date: true, value: (b: B) => datum(b.eingang_am) },
    ...(privat() ? [] : [{ key: 'zahlung', label: t('belege.zahlung'), options: ZAHLUNG.map((x) => [x, t(`belege.zahlung.${x}` as Key)] as [string, string]), value: (b: B) => (b.zahlung ? t(`belege.zahlung.${b.zahlung}` as Key) : '') }]),
    { key: 'brutto', label: t('beleg.feld.brutto'), sort: true, num: true, value: (b: B) => geld(b.brutto ?? b.betrag_gebucht) },
  ])
  let anzahl = $state<number | null>(null)
  let reload = $state(0)
  // Open Belege, for the count on the tab (also while the other tab is shown).
  let ohne = $state<number | null>(null)
  const zaehle = () => alle('belege.liste', { filter: { status: 'ohne_buchung' }, seite: 1, pro: 1 }).then((p) => (ohne = p.gefiltert), () => {})
  // Newest first, as a person looks for the latest Beleg; the header sorts the other way.
  let sortiert = false
  $effect(() => {
    if (sortiert) return
    sortiert = true
    if (!route.query.sort) untrack(() => setQuery({ sort: '-eingang_am' }))
  })
  $effect(() => {
    if (!s[2])
      untrack(() => {
        reload++
        zaehle()
      })
  })
  const offen = (id: string) => href(`/belege/${tab}/${id}`, route.query)
  const schliessen = $derived(zurueck(`/belege/${tab}`))

  async function zip() {
    const r = await command('belege.zip_exportieren', {})
    speichern(await datei(r.download_url), `decuma-belege-${heute()}.zip`)
  }

  let frage = $state<B | null>(null)
  let nichtRelevant = $state(false)
  let zuordnen = $state(false)
  const fertig = (text: string) => () => {
    toast(text)
    zaehlen()
    reload++
  }
</script>

<section class="page">
  <div class="page-head">
    <h1>{t('nav.belege')}</h1>
    <a class="btn primary" href="#/startseite/scannen"><Icon name="hochladen" size={18} />{t('eingang.hochladen')}</a>
  </div>
  {#if !privat()}
    <nav class="tabs" use:reiter aria-label={t('nav.belege')}>
      <a href="#/belege/alle" aria-current={tab === 'alle' ? 'page' : undefined}>{t('belege.tab.alle')}</a>
      <a href="#/belege/ohne-buchung" aria-current={tab === 'ohne-buchung' ? 'page' : undefined}>{t('belege.tab.ohne')}{ohne ? ` · ${ohne}` : ''}</a>
    </nav>
  {/if}
  {#if tab === 'ohne-buchung'}<p class="lead"><Glosse text={t('belege.ohne.zeile')} /></p>{/if}
  {#key tab}
    <Table
      label={tab === 'alle' ? t('nav.belege') : t('belege.tab.ohne')}
      columns={cols}
      liste="belege.liste"
      csv="belege.csv"
      fest={tab === 'ohne-buchung' ? { status: 'ohne_buchung' } : {}}
      exporte={[[t('belege.zip'), zip]]}
      {reload}
      onpage={(p) => (anzahl = p.gefiltert)}
    >
      {#snippet cell(b, c)}
        {#if c.key === 'nummer'}<a href={offen(b.beleg_id)}>{name(b)}</a>
        {:else if c.key === 'brutto'}<span class="betrag">{c.value(b)}</span>
        {:else if c.key === 'warum_offen'}<span class="status" class:attn={b.warum_offen === 'rueckfrage_offen'}><Glosse text={c.value(b)} /></span>
        {:else if c.key === 'status'}<span class="status" class:an={b.status === 'ohne_buchung'}><Glosse text={c.value(b)} /></span>
        {:else if c.key === 'zahlung'}{#if b.zahlung}<span class="status" class:attn={b.zahlung === 'offen'} class:an={b.zahlung === 'teilweise'} data-testid="beleg-zahlung"><Glosse text={c.value(b)} /></span>{/if}
        {:else}<Glosse text={c.value(b)} />{/if}
      {/snippet}
      {#snippet actions(b)}
        {#if tab === 'ohne-buchung'}
          <span class="actions left">
            {#if b.naechste_schritte.includes('buchen')}<a class="btn" href={offen(b.beleg_id)}>{t(b.warum_offen === 'noch_nicht_erfasst' ? 'karte.erfassen' : b.warum_offen === 'rueckfrage_offen' ? 'schritt.beantworten' : 'belege.buchen')}<span class="sr"> {name(b)}</span></a>{/if}
            {#if b.naechste_schritte.includes('zuordnen')}<button type="button" class="link-btn" onclick={() => ((frage = b), (zuordnen = true))}>{t('belege.zuordnen')}<span class="sr"> {name(b)}</span></button>{/if}
            {#if b.naechste_schritte.includes('nicht_relevant') && b.vorgang_id}<button type="button" class="link-btn" onclick={() => ((frage = b), (nichtRelevant = true))}>{t('belege.nicht_relevant')}<span class="sr"> {name(b)}</span></button>{/if}
          </span>
        {/if}
      {/snippet}
    </Table>
  {/key}
</section>

{#if frage?.vorgang_id}
  <NichtRelevant bind:open={nichtRelevant} vorgangId={frage.vorgang_id} titel={t('belege.nicht_relevant.frage', { beleg: name(frage) })} ondone={fertig(t('toast.erledigt'))} />
{/if}
{#if frage}
  <Zuordnen bind:open={zuordnen} belegId={frage.beleg_id} titel={t('belege.zuordnen.frage', { beleg: name(frage) })} ondone={fertig(t('toast.zugeordnet'))} />
{/if}

{#if s[2]}
  {#key s[2]}<Vorgang belegId={s[2]} close={schliessen} trail={[[tab === 'alle' ? t('nav.belege') : t('belege.tab.ohne'), schliessen]]} />{/key}
{/if}
