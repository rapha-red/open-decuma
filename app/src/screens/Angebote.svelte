<script lang="ts">
  import Glosse from '../lib/Glosse.svelte'
  import { untrack } from 'svelte'
  // Einnahmen > Angebote: a document with a few fields, not part of the books. Upload first
  // (`/angebote/hochladen`), or the same form without a document (`/angebote/neu`). The person sets
  // offen, angenommen or abgelehnt; an accepted Angebot becomes the Entwurf of a Rechnung.
  import { command, hochladen, query } from '../lib/api'
  import { t, datum } from '../lib/i18n.svelte'
  import { go } from '../lib/router.svelte'
  import { toast } from '../lib/toast.svelte'
  import { cent, dezimal, geld, original } from '../lib/buch'
  import { liste } from '../lib/liste'
  import { tip } from '../lib/tip'
  import { heute } from '../lib/mandant'
  import { punkt, type Angebot, type Partner } from '../lib/einnahmen.svelte'
  import type { Key } from '../lib/strings'
  import Table, { type Col } from '../lib/Table.svelte'
  import Sheet from '../lib/Sheet.svelte'
  import Refusal from '../lib/Refusal.svelte'
  import Icon from '../lib/Icon.svelte'

  let { id }: { id?: string } = $props()
  const basis = '/einnahmen/angebote'
  const trail = $derived<[string, string][]>([[t('nav.einnahmen'), '#/einnahmen'], [t('ein.tab.angebote'), '#' + basis]])
  const STATUS = ['offen', 'angenommen', 'abgelehnt'] as const
  const cols = $derived<Col<Angebot>[]>([
    { key: 'nummer', label: t('re.nummer'), value: (a) => a.number || a.name || t('an.ohne_nummer') },
    { key: 'kunde', label: t('re.kunde'), value: (a) => a.customer },
    { key: 'date', label: t('re.datum'), sort: true, date: true, value: (a) => datum(a.date) },
    { key: 'valid_until', label: t('an.gueltig'), sort: true, value: (a) => datum(a.valid_until) },
    { key: 'state', label: t('re.stand'), options: STATUS.map((s) => [s, t(`an.s.${s}` as Key)]), value: (a) => (a.invoice_id ? t('an.s.abgerechnet') : t(`an.s.${a.state}` as Key)) },
    { key: 'netto', label: t('re.netto'), sort: true, num: true, value: (a) => geld(a.netto) },
  ])
  let reload = $state(0)
  $effect(() => {
    if (!id) untrack(() => reload++)
  })

  // ---- the form, with or without a document ----
  let kunden = $state<Partner[]>([])
  const form = $derived(id === 'hochladen' || id === 'neu')
  $effect(() => {
    if (form && !kunden.length) liste<Partner>('business_partner.list', { filter: { role: ['kunde'], archived: ['nein'] }, sort: 'name', seite: 1, pro: 500 }).then((r) => (kunden = r.rows), () => {})
  })
  const f = $state({ kunde_id: '', nummer: '', bezeichnung: '', datum: heute(), netto: '', steuersatz: '19', gueltig_bis: '' })
  let input = $state<HTMLInputElement>()
  let datei = $state<{ name: string; hash: string } | null>(null)
  let error = $state<unknown>(null)
  let busy = $state(false)
  async function nehmen(files: FileList | null) {
    const x = files?.[0]
    if (!x) return
    try {
      datei = { name: x.name, hash: (await hochladen(x)).hash }
    } catch (e) {
      error = e
    }
  }
  async function anlegen(e: SubmitEvent) {
    e.preventDefault()
    busy = true
    error = null
    const c = cent(f.netto)
    try {
      const a = await command('quote.create', {
        customer_id: f.kunde_id,
        date: f.datum,
        netto: c === null ? f.netto : dezimal(c),
        steuersatz: f.steuersatz,
        valid_until: f.gueltig_bis || undefined,
        number: f.nummer.trim() || undefined,
        name: f.bezeichnung.trim() || undefined,
        pages: datei ? [datei.hash] : undefined,
      })
      toast(t('an.gespeichert'))
      datei = null
      go(`${basis}/${a.quote_id}`)
    } catch (err) {
      error = err
    } finally {
      busy = false
    }
  }

  // ---- one Angebot ----
  let a = $state<Angebot | null>(null)
  $effect(() => {
    if (!id || form) return
    error = null
    query('quote.get', { quote_id: id }).then(
      (x) => (a = x),
      (e) => (error = e),
    )
  })
  async function status(zustand: (typeof STATUS)[number]) {
    error = null
    try {
      a = await command('quote.set_status', { quote_id: a!.quote_id, state: zustand })
    } catch (e) {
      error = e
    }
  }
  async function umwandeln() {
    error = null
    try {
      const r = await command('quote.convert_to_invoice', { quote_id: a!.quote_id })
      toast(t('an.umgewandelt'))
      go(`/einnahmen/rechnungen/${r.invoice_id}`)
    } catch (e) {
      error = e
    }
  }
</script>

<Table label={t('ein.tab.angebote')} columns={cols} liste="quote.list" csv="angebote.csv" {reload}>
  {#snippet cell(r, c)}
    {#if c.key === 'nummer'}<a href={`#${basis}/${r.quote_id}`}><strong>{c.value(r)}</strong></a>
    {:else if c.key === 'netto'}<span class="betrag">{c.value(r)}</span>
    {:else if c.key === 'state'}<span class="status {punkt(r.state)}"><Glosse text={c.value(r)} /></span>
    {:else}<Glosse text={c.value(r)} />{/if}
  {/snippet}
</Table>
<p class="actions left unter">
  <a class="btn primary" href={`#${basis}/hochladen`} use:tip={t('an.hochladen.tip')}><Icon name="hochladen" size={18} />{t('an.hochladen')}</a>
  <a class="btn" href={`#${basis}/neu`} use:tip={t('an.neu.tip')}>{t('an.neu')}</a>
</p>

{#if form}
  <Sheet title={t(id === 'hochladen' ? 'an.hochladen' : 'an.neu')} close={'#' + basis} {trail}>
    {#if id === 'hochladen'}
      <div class="drop">
        <Icon name="hochladen" size={28} />
        {#if datei}<p data-testid="an-datei"><strong>{datei.name}</strong></p>{:else}<p>{t('an.ablegen')}</p>{/if}
        <button type="button" class="btn" onclick={() => input?.click()}>{t(datei ? 'imp.andere' : 'imp.datei')}</button>
      </div>
      <input bind:this={input} hidden type="file" accept="application/pdf,image/*" data-testid="an-dokument" onchange={(e) => nehmen(e.currentTarget.files)} />
    {/if}
    <form id="an-form" class="unter" onsubmit={anlegen}>
      <label class="field"><span>{t('re.kunde')}</span>
        <select bind:value={f.kunde_id} required aria-label={t('re.kunde')}><option value="" disabled>{t('re.kunde.waehlen')}</option>{#each kunden as k (k.business_partner_id)}<option value={k.business_partner_id}>{k.name}</option>{/each}</select>
      </label>
      <div class="paar">
        <label class="field"><span>{t('re.nummer')}</span><input bind:value={f.nummer} autocomplete="off" /></label>
        <label class="field"><span>{t('re.datum')}</span><input type="date" bind:value={f.datum} required /></label>
      </div>
      <label class="field"><span>{t('an.bezeichnung')}</span><input bind:value={f.bezeichnung} autocomplete="off" /></label>
      <div class="paar">
        <label class="field"><span>{t('re.netto')}</span><input inputmode="decimal" bind:value={f.netto} required placeholder="0,00" /></label>
        <label class="field"><span>{t('re.steuersatz')}</span><select bind:value={f.steuersatz}>{#each ['19', '7', '0'] as s (s)}<option value={s}>{s} %</option>{/each}</select></label>
      </div>
      <label class="field"><span>{t('an.gueltig')}</span><input type="date" bind:value={f.gueltig_bis} /></label>
      <p class="quiet small">{t('an.keine_buchung')}</p>
    </form>
    <Refusal {error} />
    {#snippet foot()}
      <a class="btn" href={'#' + basis}>{t('aktion.abbrechen')}</a>
      <button type="submit" form="an-form" class="btn primary" disabled={busy}>{t('aktion.speichern')}</button>
    {/snippet}
  </Sheet>
{:else if id}
  <Sheet title={a ? a.number || a.name || t('an.ohne_nummer') : t('an.titel')} sub={a?.customer} close={'#' + basis} {trail}>
    {#if a}
      <p class="hero-betrag">{geld(a.netto)}</p>
      <dl class="kv">
        <div><dt>{t('re.datum')}</dt><dd>{datum(a.date)}</dd></div>
        {#if a.valid_until}<div><dt>{t('an.gueltig')}</dt><dd>{datum(a.valid_until)}</dd></div>{/if}
        <div><dt>{t('re.steuersatz')}</dt><dd>{a.steuersatz} %</dd></div>
        <div><dt>{t('an.brutto')}</dt><dd>{geld(a.brutto)}</dd></div>
        {#if a.invoice_id}<div><dt>{t('ein.tab.rechnungen')}</dt><dd><a href={'#/einnahmen/rechnungen/' + a.invoice_id}>{t('an.zur_rechnung')}</a></dd></div>{/if}
      </dl>
      {#if !a.invoice_id}
        <div class="field">
          <span class="label" id="an-st">{t('re.stand')}</span>
          <div class="seg" role="group" aria-labelledby="an-st">
            {#each STATUS as s (s)}<button type="button" class="btn" aria-pressed={a.state === s} onclick={() => status(s)}>{t(`an.s.${s}` as Key)}</button>{/each}
          </div>
        </div>
      {/if}
      {#each a.pages as h, i (h)}<button type="button" class="btn" onclick={() => original({ hash: h, media_type: 'application/pdf' }, `angebot-${a!.number ?? i + 1}`)}><Icon name="runterladen" size={18} />{t('an.dokument')}</button>{/each}
    {/if}
    <Refusal {error} />
    {#snippet foot()}
      {#if a && !a.invoice_id}
        {#if a.state !== 'angenommen'}<span class="quiet small">{t('an.erst_annehmen')}</span>{/if}
        <button type="button" class="btn primary" disabled={a.state !== 'angenommen'} onclick={umwandeln}>{t('an.umwandeln')}</button>
      {/if}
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
</style>
