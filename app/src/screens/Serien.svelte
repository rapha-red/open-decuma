<script lang="ts">
  import Glosse from '../lib/Glosse.svelte'
  import { untrack } from 'svelte'
  // Einnahmen > Wiederkehrend: series of Rechnungen. A series has a Kunde, positions, an interval,
  // a first run and "ohne Ende" or a last day; "Pausieren" and "Fortsetzen". Its sheet shows the
  // next run with its amount and the next three dates. Each run creates an Entwurf; it is issued
  // and sent only as the Freigaberichtlinie allows.
  import { command, query } from '../lib/api'
  import { t, datum } from '../lib/i18n.svelte'
  import { go } from '../lib/router.svelte'
  import { toast } from '../lib/toast.svelte'
  import { geld, typedNumber } from '../lib/buch'
  import { liste } from '../lib/liste'
  import { heute } from '../lib/mandant'
  import { punkt, type Partner, type Produkt, type Serie } from '../lib/einnahmen.svelte'
  import type { Key } from '../lib/strings'
  import Table, { type Col } from '../lib/Table.svelte'
  import Sheet from '../lib/Sheet.svelte'
  import Refusal from '../lib/Refusal.svelte'
  import Icon from '../lib/Icon.svelte'

  let { id }: { id?: string } = $props()
  const basis = '/einnahmen/wiederkehrend'
  const trail = $derived<[string, string][]>([[t('nav.einnahmen'), '#/einnahmen'], [t('ein.tab.wiederkehrend'), '#' + basis]])
  const INTERVALLE = ['monat', 'quartal', 'jahr'] as const
  const ZUST = ['aktiv', 'pausiert', 'beendet'] as const
  const cols = $derived<Col<Serie>[]>([
    { key: 'kunde', label: t('re.kunde'), value: (s) => s.customer },
    { key: 'intervall', label: t('se.intervall'), options: INTERVALLE.map((i) => [i, t(`se.i.${i}` as Key)]), value: (s) => t(`se.i.${s.intervall}` as Key) },
    { key: 'naechster_lauf', label: t('se.naechster'), sort: true, date: true, value: (s) => (s.naechster_lauf ? datum(s.naechster_lauf.date) : '–') },
    { key: 'state', label: t('re.stand'), options: ZUST.map((z) => [z, t(`se.z.${z}` as Key)]), value: (s) => t(`se.z.${s.state}` as Key) },
    { key: 'betrag', label: t('re.betrag'), num: true, value: (s) => (s.naechster_lauf?.brutto != null ? geld(s.naechster_lauf.brutto) : '') },
  ])
  let reload = $state(0)
  $effect(() => {
    if (!id) untrack(() => reload++)
  })
  let error = $state<unknown>(null)
  async function umschalten(s: Serie) {
    error = null
    try {
      const n = s.state === 'pausiert' ? await command('recurring_invoice.resume', { recurring_invoice_id: s.recurring_invoice_id }) : await command('recurring_invoice.pause', { recurring_invoice_id: s.recurring_invoice_id })
      toast(t(n.state === 'pausiert' ? 'se.pausiert' : 'se.fortgesetzt'))
      reload++
      if (serie?.recurring_invoice_id === s.recurring_invoice_id) serie = n
    } catch (e) {
      error = e
    }
  }

  // ---- a new series ----
  let kunden = $state<Partner[]>([])
  let produkte = $state<Produkt[]>([])
  $effect(() => {
    if (id !== 'neu' || kunden.length) return
    liste<Partner>('business_partner.list', { filter: { role: ['kunde'], archived: ['nein'] }, sort: 'name', seite: 1, pro: 500 }).then((r) => (kunden = r.rows), () => {})
    liste<Produkt>('product.list', { filter: { archived: ['nein'] }, sort: 'name', seite: 1, pro: 500 }).then((r) => (produkte = r.rows), () => {})
  })
  const f = $state({ kunde_id: '', zeilen: [{ produkt_id: '', menge: '1' }], intervall: 'monat' as (typeof INTERVALLE)[number], erster_lauf: heute(), ohneEnde: true, letzter_tag: '', ausstellen: false, senden: false })
  let busy = $state(false)
  async function anlegen(e: SubmitEvent) {
    e.preventDefault()
    busy = true
    error = null
    try {
      const s = await command('recurring_invoice.create', {
        customer_id: f.kunde_id,
        line_items: f.zeilen.filter((z) => z.produkt_id).map((z) => ({ product_id: z.produkt_id, quantity: typedNumber(String(z.menge || '1')) })),
        intervall: f.intervall,
        erster_lauf: f.erster_lauf,
        last_day: f.ohneEnde ? undefined : f.letzter_tag,
        ausstellen: f.ausstellen,
        senden: f.ausstellen && f.senden,
      })
      toast(t('se.angelegt'))
      go(`${basis}/${s.recurring_invoice_id}`)
    } catch (err) {
      error = err
    } finally {
      busy = false
    }
  }

  // ---- one series ----
  let serie = $state<Serie | null>(null)
  $effect(() => {
    if (!id || id === 'neu') return
    error = null
    query('recurring_invoice.get', { recurring_invoice_id: id }).then(
      (s) => (serie = s),
      (e) => (error = e),
    )
  })
</script>

<Refusal {error} />
<Table label={t('ein.tab.wiederkehrend')} columns={cols} liste="recurring_invoice.list" {reload}>
  {#snippet cell(r, c)}
    {#if c.key === 'kunde'}<a href={`#${basis}/${r.recurring_invoice_id}`}>{r.customer}</a>
    {:else if c.key === 'betrag'}<span class="betrag">{c.value(r)}</span>
    {:else if c.key === 'state'}<span class="status {punkt(r.state)}"><Glosse text={c.value(r)} /></span>
    {:else}<Glosse text={c.value(r)} />{/if}
  {/snippet}
  {#snippet actions(r)}
    {#if r.state !== 'beendet'}<button type="button" class="btn" aria-pressed={r.state === 'pausiert'} onclick={() => umschalten(r)}>{t(r.state === 'pausiert' ? 'se.fortsetzen' : 'se.pausieren')}</button>{/if}
  {/snippet}
</Table>
<p class="actions left unter"><a class="btn" href={`#${basis}/neu`}>{t('se.neu')}</a></p>

{#if id === 'neu'}
  <Sheet title={t('se.neu')} sub={t('se.zeile')} close={'#' + basis} {trail}>
    <form id="se-form" onsubmit={anlegen}>
      <label class="field"><span>{t('re.kunde')}</span>
        <select bind:value={f.kunde_id} required aria-label={t('re.kunde')}><option value="" disabled>{t('re.kunde.waehlen')}</option>{#each kunden as k (k.business_partner_id)}<option value={k.business_partner_id}>{k.name}</option>{/each}</select>
      </label>
      {#each f.zeilen as z, i (i)}
        <div class="paar">
          <label class="field"><span>{t('re.produkt', { n: i + 1 })}</span>
            <select bind:value={z.produkt_id} required aria-label={t('re.produkt', { n: i + 1 })}><option value="" disabled>{t('se.produkt.waehlen')}</option>{#each produkte as p (p.product_id)}<option value={p.product_id}>{p.name} · {geld(p.net_price)}</option>{/each}</select>
          </label>
          <label class="field"><span>{t('re.menge', { n: i + 1 })}</span><input inputmode="decimal" bind:value={z.menge} /></label>
        </div>
      {/each}
      <p><button type="button" class="link-btn" onclick={() => f.zeilen.push({ produkt_id: '', menge: '1' })}>{t('re.zeile.neu')}</button></p>
      <div class="field">
        <span class="label" id="se-i">{t('se.intervall')}</span>
        <div class="seg" role="group" aria-labelledby="se-i">
          {#each INTERVALLE as x (x)}<button type="button" class="btn" aria-pressed={f.intervall === x} onclick={() => (f.intervall = x)}>{t(`se.i.${x}` as Key)}</button>{/each}
        </div>
      </div>
      <label class="field"><span>{t('se.erster')}</span><input type="date" bind:value={f.erster_lauf} required /></label>
      <fieldset class="ende">
        <legend>{t('se.ende')}</legend>
        <label class="check"><input type="radio" name="se-ende" checked={f.ohneEnde} onchange={() => (f.ohneEnde = true)} /><span>{t('se.ohne_ende')}</span></label>
        <label class="check"><input type="radio" name="se-ende" checked={!f.ohneEnde} onchange={() => (f.ohneEnde = false)} /><span>{t('se.bis')}</span></label>
        {#if !f.ohneEnde}<label class="field"><span class="sr">{t('se.bis')}</span><input type="date" bind:value={f.letzter_tag} min={f.erster_lauf} required /></label>{/if}
      </fieldset>
      <label class="check"><input type="checkbox" bind:checked={f.ausstellen} /><span>{t('se.ausstellen')}</span></label>
      {#if f.ausstellen}<label class="check"><input type="checkbox" bind:checked={f.senden} /><span>{t('se.senden')}</span></label>{/if}
      <p class="quiet small">{t('se.entwurf')}</p>
    </form>
    {#snippet foot()}
      <a class="btn" href={'#' + basis}>{t('aktion.abbrechen')}</a>
      <button type="submit" form="se-form" class="btn primary" disabled={busy}>{t('se.anlegen')}</button>
    {/snippet}
  </Sheet>
{:else if id}
  <Sheet title={serie ? serie.customer : t('ein.tab.wiederkehrend')} sub={serie ? `${t(`se.i.${serie.intervall}` as Key)} · ${t(`se.z.${serie.state}` as Key)}` : undefined} close={'#' + basis} {trail}>
    {#if serie}
      <div class="note" data-testid="naechster-lauf">
        <p><strong>{t('se.naechster')}:</strong> {serie.naechster_lauf ? `${datum(serie.naechster_lauf.date)} · ${geld(serie.naechster_lauf.brutto ?? serie.naechster_lauf.netto)}` : t('se.keiner')}</p>
        {#if serie.naechste_termine.length}<p class="small">{t('se.termine')}: {serie.naechste_termine.map((d) => datum(d)).join(' · ')}</p>{/if}
      </div>
      <dl class="kv">
        <div><dt>{t('se.erster')}</dt><dd>{datum(serie.erster_lauf)}</dd></div>
        <div><dt>{t('se.ende')}</dt><dd>{serie.last_day ? datum(serie.last_day) : t('se.ohne_ende')}</dd></div>
        <div><dt>{t('se.ausstellen')}</dt><dd>{t(serie.ausstellen ? 'se.ja' : 'se.nein')}</dd></div>
      </dl>
      <h3>{t('se.laeufe')}</h3>
      <ul class="rows">
        {#each serie.laeufe as l (l.date)}
          <li class="row static lauf"><span>{datum(l.date)}</span>{#if l.invoice_id}<a href={'#/einnahmen/rechnungen/' + l.invoice_id}>{t('se.zum_entwurf')}</a>{:else if l.question_id}<a href="#/eingang">{t('se.rueckfrage')}</a>{/if}</li>
        {:else}
          <li class="quiet">{t('se.noch_keiner')}</li>
        {/each}
      </ul>
    {/if}
    {#snippet foot()}
      {#if serie && serie.state !== 'beendet'}<button type="button" class="btn primary" onclick={() => umschalten(serie!)}>{t(serie.state === 'pausiert' ? 'se.fortsetzen' : 'se.pausieren')}</button>{/if}
    {/snippet}
  </Sheet>
{/if}

<style>
  .seg {
    display: flex;
    flex-wrap: wrap;
    gap: var(--s2);
  }
  .seg [aria-pressed='true'] {
    background: var(--ink);
    color: var(--bg);
    border-color: var(--ink);
  }
  .ende {
    border: 0;
    padding: 0;
    margin: 0 0 var(--s4);
  }
  .ende legend {
    font-size: var(--fs-sm);
    font-weight: var(--fw-semibold);
    padding: 0;
  }
  .lauf {
    grid-template-columns: minmax(0, 1fr) auto;
  }
</style>
