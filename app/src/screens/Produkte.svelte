<script lang="ts">
  import Glosse from '../lib/Glosse.svelte'
  import { untrack } from 'svelte'
  // Produkte and Leistungen (`#/einnahmen/produkte`): name, unit, net price and the Kategorie that
  // stands for Konto and Steuerschlüssel. A row opens its form; a price change applies to every
  // Entwurf created afterwards, never to an issued Rechnung.
  import { command } from '../lib/api'
  import { app } from '../lib/app.svelte'
  import { t } from '../lib/i18n.svelte'
  import { go } from '../lib/router.svelte'
  import { toast } from '../lib/toast.svelte'
  import { cent, dezimal, eingabe, geld, kategorien, type Kategorie } from '../lib/buch'
  import { liste } from '../lib/liste'
  import type { Produkt } from '../lib/einnahmen.svelte'
  import Table, { type Col } from '../lib/Table.svelte'
  import Sheet from '../lib/Sheet.svelte'
  import Refusal from '../lib/Refusal.svelte'

  let { id }: { id?: string } = $props()
  const basis = '/einnahmen/produkte'
  const trail = $derived<[string, string][]>([[t('nav.einnahmen'), '#/einnahmen'], [t('ein.tab.produkte'), '#' + basis]])

  let kats = $state<Kategorie[]>([])
  // The form waits for the Kategorien too: a select bound to a Kategorie without its option reads
  // empty, and the required field then blocks saving without a word.
  let katsDa = $state(false)
  kategorien().then((k) => (kats = k.filter((x) => x.richtung === 'einnahme')), () => {}).finally(() => (katsDa = true))
  const satzVon = (k: string) => kats.find((x) => x.schluessel === k)?.satz ?? k
  const cols = $derived<Col<Produkt>[]>([
    { key: 'name', label: t('pr.name'), sort: true, value: (p) => p.name },
    { key: 'einheit', label: t('pr.einheit'), value: (p) => p.einheit },
    { key: 'kategorie', label: t('pr.kategorie'), options: kats.map((k) => [k.schluessel, k.satz] as [string, string]), value: (p) => satzVon(p.kategorie) },
    { key: 'preis_netto', label: t('pr.preis'), sort: true, value: (p) => geld(p.preis_netto) },
  ])
  let reload = $state(0)
  $effect(() => {
    if (!id) untrack(() => reload++)
  })

  const leer = () => ({ name: '', einheit: '', preis: '', kategorie: '', steuersatz: '', art: 'leistung', beschreibung: '' })
  let f = $state(leer())
  let p = $state<Produkt | null>(null)
  let error = $state<unknown>(null)
  let busy = $state(false)
  $effect(() => {
    if (!id) return
    error = null
    p = null
    f = leer()
    if (id === 'neu') return
    const gesucht = id
    // The list query is the reading of one Produkt as well. The form shows once it has arrived, so
    // nothing typed before is overwritten by it.
    liste<Produkt>('produkt.liste', { filter: {}, seite: 1, pro: 500 }).then(
      (r) => {
        if (gesucht !== id) return
        p = r.rows.find((x) => x.produkt_id === id) ?? null
        if (p) f = { name: p.name, einheit: p.einheit, preis: eingabe(cent(String(p.preis_netto))), kategorie: p.kategorie, steuersatz: p.steuersatz == null ? '' : String(p.steuersatz), art: p.art, beschreibung: p.beschreibung ?? '' }
      },
      (e) => (error = e),
    )
  })
  const saetze = $derived(Object.keys(kats.find((k) => k.schluessel === f.kategorie)?.steuerschluessel ?? {}))
  $effect(() => {
    if (saetze.length && !saetze.includes(f.steuersatz)) f.steuersatz = saetze[0]
  })

  async function speichern(e: SubmitEvent) {
    e.preventDefault()
    busy = true
    error = null
    const c = cent(f.preis)
    const eingabe = { name: f.name.trim(), einheit: f.einheit.trim(), preis_netto: c === null ? f.preis : dezimal(c), kategorie: f.kategorie, steuersatz: f.steuersatz || undefined, art: f.art as 'leistung' | 'lieferung', beschreibung: f.beschreibung.trim() || undefined }
    try {
      if (p) await command('produkt.aendern', { produkt_id: p.produkt_id, ...eingabe })
      else await command('produkt.anlegen', eingabe)
      toast(t('pr.gespeichert'))
      go(basis)
    } catch (err) {
      error = err
    } finally {
      busy = false
    }
  }
  async function archivieren() {
    try {
      await command('produkt.archivieren', { produkt_id: p!.produkt_id })
      toast(t('pr.archiviert'))
      go(basis)
    } catch (err) {
      error = err
    }
  }
</script>

<Table label={t('ein.tab.produkte')} columns={cols} liste="produkt.liste" csv="produkte.csv" fest={{ archiviert: ['nein'] }} {reload}>
  {#snippet cell(r, c)}
    {#if c.key === 'name'}<a href={`#${basis}/${r.produkt_id}`}>{r.name}</a>
    {:else if c.key === 'preis_netto'}<span class="betrag">{c.value(r)}</span>
    {:else}<Glosse text={c.value(r)} />{/if}
  {/snippet}
</Table>
<p class="actions left unter"><a class="btn" href={`#${basis}/neu`}>{t('pr.neu')}</a></p>

{#if id}
  <Sheet title={p ? p.name : t('pr.neu')} close={'#' + basis} {trail}>
    {#if (id === 'neu' || p) && katsDa}
    <form id="pr-form" onsubmit={speichern}>
      <label class="field"><span>{t('pr.name')}</span><input bind:value={f.name} required autocomplete="off" /></label>
      <div class="paar">
        <label class="field"><span>{t('pr.einheit')}</span><input bind:value={f.einheit} required autocomplete="off" placeholder={t('pr.einheit.beispiel')} /></label>
        <label class="field"><span>{t('pr.preis')}</span><input inputmode="decimal" bind:value={f.preis} required placeholder="0,00" /></label>
      </div>
      <label class="field">
        <span>{t('pr.kategorie')}</span>
        <select bind:value={f.kategorie} required>
          <option value="" disabled>{t('erfassen.kategorie.waehlen')}</option>
          {#each kats as k (k.schluessel)}<option value={k.schluessel}>{k.satz}</option>{/each}
        </select>
      </label>
      <div class="paar">
        {#if saetze.length > 1}
          <label class="field"><span>{t('pr.steuersatz')}</span><select bind:value={f.steuersatz}>{#each saetze as s (s)}<option value={s}>{s} %</option>{/each}</select></label>
        {/if}
        <label class="field"><span>{t('pr.art')}</span><select bind:value={f.art}><option value="leistung">{t('pr.art.leistung')}</option><option value="lieferung">{t('pr.art.lieferung')}</option></select></label>
      </div>
      {#if app.profi && f.kategorie}{@const k = kats.find((x) => x.schluessel === f.kategorie)}{#if k}<p class="quiet mono">{k.konto} · {k.steuerschluessel[f.steuersatz] ?? ''}</p>{/if}{/if}
      <label class="field"><span>{t('pr.beschreibung')}</span><input bind:value={f.beschreibung} autocomplete="off" /></label>
    </form>
    {:else if !error}<p class="quiet" role="status">{t('au.laedt')}</p>{/if}
    <Refusal {error} />
    {#snippet foot()}
      {#if p && !p.archiviert_am}<button type="button" class="btn links-weg" onclick={archivieren}>{t('gp.archivieren')}</button>{/if}
      <a class="btn" href={'#' + basis}>{t('aktion.abbrechen')}</a>
      <button type="submit" form="pr-form" class="btn primary" disabled={busy}>{t('aktion.speichern')}</button>
    {/snippet}
  </Sheet>
{/if}

<style>
  .links-weg {
    margin-right: auto;
  }
</style>
