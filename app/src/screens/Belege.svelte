<script lang="ts">
  import Glosse from '../lib/Glosse.svelte'
  // Belege: every Beleg in the shared table with "Originaldateien (ZIP)" in the export menu; the
  // filter "Ohne Buchung" (a pressed toggle with its count, route /belege/ohne-buchung) says why these are open and offers per row "Buchen", "Zu einer Buchung
  // hinzufügen" and "Nicht relevant". A Beleg opens as a sheet below the list. A Mandant "Privat"
  // has the list and the Beleg with its original only.
  import { tip } from '../lib/tip'
  import { untrack } from 'svelte'
  import { command, datei, type Schemas, type Warnung } from '../lib/api'
  import { privat, zaehlen } from '../lib/app.svelte'
  import { t, datum } from '../lib/i18n.svelte'
  import { seg, route, href, go, setQuery } from '../lib/router.svelte'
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
  const name = (b: B) => b.issuer || t('beleg.nummer', { n: b.number })
  const cols = $derived<Col<B>[]>([
    { key: 'number', label: t('belege.beleg'), sort: true, value: name },
    ...(tab === 'ohne-buchung'
      ? [{ key: 'warum_offen', label: t('belege.warum'), value: (b: B) => (b.warum_offen ? t(`warum.${b.warum_offen}` as Key) : '') }]
      : [
          { key: 'belegart', label: t('belege.art'), options: ARTEN.map((a) => [a, t(`belegart.${a}` as Key)] as [string, string]), value: (b: B) => (b.belegart ? t(`belegart.${b.belegart}` as Key) : '') },
          ...(privat() ? [] : [{ key: 'status', label: t('belege.status'), options: STATUS.map((x) => [x, t(`belegstatus.${x}` as Key)] as [string, string]), value: (b: B) => t(`belegstatus.${b.status}` as Key) }]),
        ]),
    { key: 'belegdatum', label: t('beleg.feld.belegdatum'), sort: true, value: (b: B) => datum(b.belegdatum) },
    { key: 'eingang_am', label: t('belege.eingang'), sort: true, date: true, value: (b: B) => datum(b.eingang_am) },
    ...(privat() ? [] : [{ key: 'payment', label: t('belege.zahlung'), options: ZAHLUNG.map((x) => [x, t(`belege.zahlung.${x}` as Key)] as [string, string]), value: (b: B) => (b.payment ? t(`belege.zahlung.${b.payment}` as Key) : '') }]),
    { key: 'brutto', label: t('beleg.feld.brutto'), sort: true, num: true, value: (b: B) => geld(b.brutto ?? b.amount_posted) },
  ])
  let anzahl = $state<number | null>(null)
  let reload = $state(0)
  // Open Belege, for the count on the filter (also while it is off).
  let ohne = $state<number | null>(null)
  const zaehle = () => alle('beleg.list', { filter: { status: 'ohne_buchung' }, seite: 1, pro: 1 }).then((p) => (ohne = p.gefiltert), () => {})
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
    const r: { download_url: string; payroll_included: boolean; warnings?: Warnung[] } = await command('beleg.export_zip', {})
    speichern(await datei(r.download_url), `decuma-belege${r.payroll_included ? '' : '-ohne-lohn'}-${heute()}.zip`)
    if (r.warnings?.length) toast(r.warnings.map((w) => w.text).join(' '))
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
    <p class="filter-zeile">
      <button type="button" class="btn" aria-pressed={tab === 'ohne-buchung'} use:tip={t('belege.ohne.tip')} onclick={() => go(tab === 'ohne-buchung' ? '/belege/alle' : '/belege/ohne-buchung')}>
        <Icon name={tab === 'ohne-buchung' ? 'check' : 'belege'} size={16} />{t('belege.tab.ohne')}{#if ohne}<span class="zahl">{ohne}</span>{/if}
      </button>
      {#if tab === 'ohne-buchung'}<a class="quiet" href="#/belege/alle">{t('belege.alle_zeigen')}</a>{/if}
    </p>
  {/if}
  {#if tab === 'ohne-buchung'}<p class="lead"><Glosse text={t('belege.ohne.zeile')} /></p>{/if}
  {#key tab}
    <Table
      label={tab === 'alle' ? t('nav.belege') : t('belege.tab.ohne')}
      columns={cols}
      liste="beleg.list"
      csv="belege.csv"
      fest={tab === 'ohne-buchung' ? { status: 'ohne_buchung' } : {}}
      exporte={[[t('belege.zip'), zip]]}
      {reload}
      onpage={(p) => (anzahl = p.gefiltert)}
    >
      {#snippet cell(b, c)}
        {#if c.key === 'number'}<a href={offen(b.beleg_id)}>{name(b)}</a>
        {:else if c.key === 'brutto'}<span class="betrag">{c.value(b)}</span>
        {:else if c.key === 'warum_offen'}<span class="status" class:attn={b.warum_offen === 'rueckfrage_offen'}><Glosse text={c.value(b)} /></span>
        {:else if c.key === 'status'}<span class="status" class:an={b.status === 'ohne_buchung'}><Glosse text={c.value(b)} /></span>
        {:else if c.key === 'payment'}{#if b.payment}<span class="status" class:attn={b.payment === 'offen'} class:an={b.payment === 'teilweise'} data-testid="beleg-zahlung"><Glosse text={c.value(b)} /></span>{/if}
        {:else}<Glosse text={c.value(b)} />{/if}
      {/snippet}
      {#snippet actions(b)}
        {#if tab === 'ohne-buchung'}
          <span class="actions left">
            {#if b.next_steps.includes('buchen')}<a class="btn" href={offen(b.beleg_id)}>{t(b.warum_offen === 'noch_nicht_erfasst' ? 'karte.erfassen' : b.warum_offen === 'rueckfrage_offen' ? 'schritt.beantworten' : 'belege.buchen')}<span class="sr"> {name(b)}</span></a>{/if}
            {#if b.next_steps.includes('zuordnen')}<button type="button" class="link-btn" onclick={() => ((frage = b), (zuordnen = true))}>{t('belege.zuordnen')}<span class="sr"> {name(b)}</span></button>{/if}
            {#if b.next_steps.includes('nicht_relevant') && b.case_id}<button type="button" class="link-btn" onclick={() => ((frage = b), (nichtRelevant = true))}>{t('belege.nicht_relevant')}<span class="sr"> {name(b)}</span></button>{/if}
          </span>
        {/if}
      {/snippet}
    </Table>
  {/key}
</section>

{#if frage?.case_id}
  <NichtRelevant bind:open={nichtRelevant} vorgangId={frage.case_id} titel={t('belege.nicht_relevant.frage', { beleg: name(frage) })} ondone={fertig(t('toast.erledigt'))} />
{/if}
{#if frage}
  <Zuordnen bind:open={zuordnen} belegId={frage.beleg_id} titel={t('belege.zuordnen.frage', { beleg: name(frage) })} ondone={fertig(t('toast.zugeordnet'))} />
{/if}

{#if s[2]}
  {#key s[2]}<Vorgang belegId={s[2]} close={schliessen} trail={[[tab === 'alle' ? t('nav.belege') : t('belege.tab.ohne'), schliessen]]} />{/key}
{/if}

<style>
  .filter-zeile {
    display: flex;
    align-items: center;
    gap: var(--s4);
    margin-bottom: var(--s4);
  }
  .zahl {
    min-width: 20px;
    padding: 0 6px;
    border-radius: 10px;
    background: var(--attn);
    color: #fff;
    font-size: var(--fs-xs);
    line-height: 20px;
    text-align: center;
  }
</style>
