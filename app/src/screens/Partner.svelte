<script lang="ts">
  import { untrack } from 'svelte'
  // Kunden (`#/einnahmen/kunden`) and Lieferanten (`#/ausgaben/lieferanten`): one list of
  // Geschäftspartner per role, a row opens its form with its Rechnungen, Offene Posten and
  // Buchungen; "neu" is the empty form and "import" the CSV import with mapping and preview.
  import { command, query, type Warnung } from '../lib/api'
  import { t, datum } from '../lib/i18n.svelte'
  import { go } from '../lib/router.svelte'
  import { app } from '../lib/app.svelte'
  import { tip } from '../lib/tip'
  import { toast } from '../lib/toast.svelte'
  import { geld } from '../lib/buch'
  import type { Partner } from '../lib/einnahmen.svelte'
  import type { Key } from '../lib/strings'
  import Table, { type Col } from '../lib/Table.svelte'
  import Sheet from '../lib/Sheet.svelte'
  import Refusal from '../lib/Refusal.svelte'
  import Warnungen from '../lib/Warnungen.svelte'
  import Icon from '../lib/Icon.svelte'
  import PartnerImport from './PartnerImport.svelte'

  let { rolle, id }: { rolle: 'kunde' | 'lieferant'; id?: string } = $props()
  const basis = $derived(rolle === 'kunde' ? '/einnahmen/kunden' : '/ausgaben/lieferanten')
  const titel = $derived(t(rolle === 'kunde' ? 'ein.tab.kunden' : 'aus.tab.lieferanten'))
  const trail = $derived<[string, string][]>([[t(rolle === 'kunde' ? 'nav.einnahmen' : 'nav.ausgaben'), '#' + basis], [titel, '#' + basis]])

  const SITZ = ['inland', 'eu', 'drittland'] as const
  const cols = $derived<Col<Partner>[]>([
    { key: 'name', label: t('gp.name'), sort: true, value: (p) => p.name },
    { key: 'nummer', label: t('gp.nummer'), sort: true, value: (p) => p.nummer ?? '' },
    { key: 'ort', label: t('gp.ort'), value: (p) => [p.plz, p.ort].filter(Boolean).join(' ') + (p.land !== 'DE' ? ` · ${p.land}` : '') },
    { key: 'sitz', label: t('gp.sitz'), hidden: true, options: SITZ.map((x) => [x, t(`gp.sitz.${x}` as Key)]), value: () => '' },
    { key: 'email_rechnung', label: t('gp.email'), value: (p) => p.email_rechnung ?? '' },
  ])
  let reload = $state(0)
  $effect(() => {
    if (!id) untrack(() => reload++)
  })

  // ---- the form: empty for "neu", filled for a record ----
  const leer = () => ({ name: '', nummer: '', strasse: '', plz: '', ort: '', land: 'DE', sitz: 'inland', email_rechnung: '', ust_idnr: '', steuernummer: '', zahlungsziel_tage: '', kundenart: 'unternehmer', leitweg_id: '', e_rechnung: '', beziehung: '' })
  let f = $state(leer())
  let p = $state<(Partner & { rechnungen?: { rechnung_id: string; nummer?: string | null; zustand: string; brutto: string | number }[]; offene_posten?: { posten_id: string; text: string; rest: string | number }[]; buchungen?: { buchung_id: string; nummer: number; datum: string; text: string; betrag: string | number }[] }) | null>(null)
  let error = $state<unknown>(null)
  let warnungen = $state<Warnung[]>([])
  let busy = $state(false)
  const form = $derived(id && id !== 'import')
  $effect(() => {
    if (!form) return
    error = null
    if (id === 'neu') {
      p = null
      f = leer()
      return
    }
    query('geschaeftspartner.lesen', { geschaeftspartner_id: id! }).then(
      (r) => {
        if (rolle === 'lieferant') query('geschaeftspartner.kuenstler_lesen', { geschaeftspartner_id: id! }).then((k) => (kue = { kuenstler: k.kuenstler, art: k.art ?? 'natuerliche_person' }), () => {})
        p = r as typeof p
        f = { ...leer(), ...Object.fromEntries(Object.entries(r).map(([k, v]) => [k, v == null ? '' : String(v)])), kundenart: r.kundenart ?? 'unternehmer' }
      },
      (e) => (error = e),
    )
  })
  // Künstler or Publizist (Künstlersozialabgabe): saved at once, with the legal form that may exclude it.
  const ARTEN = ['natuerliche_person', 'gbr', 'juristische_person', 'ohg', 'kg', 'verwertungsgesellschaft'] as const
  let kue = $state<{ kuenstler: boolean; art: (typeof ARTEN)[number] }>({ kuenstler: false, art: 'natuerliche_person' })
  const kuenstlerSetzen = () =>
    command('geschaeftspartner.kuenstler_markieren', { geschaeftspartner_id: p!.geschaeftspartner_id, kuenstler: kue.kuenstler, art: kue.art }).then(
      () => toast(t('toast.gespeichert')),
      (e) => (error = e),
    )
  const opt = (v: string) => v.trim() || undefined
  async function speichern(e: SubmitEvent) {
    e.preventDefault()
    busy = true
    error = null
    warnungen = []
    const eingabe = {
      name: f.name.trim(),
      nummer: opt(f.nummer),
      strasse: opt(f.strasse),
      plz: opt(f.plz),
      ort: opt(f.ort),
      land: f.land.trim().toUpperCase() || 'DE',
      sitz: (f.land.trim().toUpperCase() || 'DE') === 'DE' ? 'inland' : f.sitz,
      email_rechnung: opt(f.email_rechnung),
      ust_idnr: opt(f.ust_idnr),
      steuernummer: opt(f.steuernummer),
      zahlungsziel_tage: f.zahlungsziel_tage === '' ? undefined : Number(f.zahlungsziel_tage),
      kundenart: rolle === 'kunde' ? f.kundenart : undefined,
      leitweg_id: rolle === 'kunde' ? opt(f.leitweg_id) : undefined,
      e_rechnung: rolle === 'kunde' ? f.e_rechnung || undefined : undefined,
      beziehung: f.beziehung || (p?.beziehung ? 'keine' : undefined),
    } as Record<string, unknown>
    try {
      const r = p
        ? await command('geschaeftspartner.aendern', { geschaeftspartner_id: p.geschaeftspartner_id, ...eingabe } as never)
        : await command('geschaeftspartner.anlegen', { rollen: [rolle], ...eingabe } as never)
      toast(t('gp.gespeichert'))
      if (r.warnungen?.length) {
        warnungen = r.warnungen
        if (!p) go(`${basis}/${r.geschaeftspartner_id}`)
      } else go(basis)
    } catch (err) {
      error = err
    } finally {
      busy = false
    }
  }
  let pruefung = $state<{ ergebnis: string; folge?: string | null; format_gueltig?: boolean | null } | null>(null)
  async function pruefen() {
    error = null
    try {
      pruefung = await command('ustidnr.pruefen', { ust_idnr: f.ust_idnr.trim(), geschaeftspartner_id: p?.geschaeftspartner_id })
    } catch (err) {
      error = err
    }
  }
  async function archivieren() {
    try {
      await command('geschaeftspartner.archivieren', { geschaeftspartner_id: p!.geschaeftspartner_id })
      toast(t('gp.archiviert'))
      go(basis)
    } catch (err) {
      error = err
    }
  }
</script>

<Table label={titel} columns={cols} liste="geschaeftspartner.liste" csv={rolle === 'kunde' ? 'kunden.csv' : 'lieferanten.csv'} fest={{ rolle: [rolle], archiviert: ['nein'] }} {reload}>
  {#snippet cell(r, c)}
    {#if c.key === 'name'}<a href={`#${basis}/${r.geschaeftspartner_id}`}>{r.name}</a>{:else}{c.value(r)}{/if}
  {/snippet}
</Table>
<p class="actions left unter">
  <a class="btn" href={`#${basis}/neu`}>{t(rolle === 'kunde' ? 'gp.neu.kunde' : 'gp.neu.lieferant')}</a>
  <a class="btn" href={`#${basis}/import`}><Icon name="hochladen" size={18} />{t('gp.import')}</a>
</p>

{#if id === 'import'}
  <PartnerImport {rolle} close={'#' + basis} {trail} />
{:else if form}
  <Sheet title={p ? p.name : t(rolle === 'kunde' ? 'gp.neu.kunde' : 'gp.neu.lieferant')} close={'#' + basis} {trail}>
    {#if id === 'neu'}<p class="quiet small">{t('gp.viele')} <a href={`#${basis}/import`}>{t('gp.import')}</a></p>{/if}
    <form id="gp-form" onsubmit={speichern}>
      <label class="field"><span>{t('gp.name')}</span><input bind:value={f.name} required autocomplete="off" /></label>
      <div class="paar">
        <label class="field"><span>{t('gp.nummer')}</span><input bind:value={f.nummer} autocomplete="off" /></label>
        {#if rolle === 'kunde'}
          <label class="field"><span>{t('gp.kundenart')}</span><select bind:value={f.kundenart}><option value="unternehmer">{t('gp.kundenart.unternehmer')}</option><option value="verbraucher">{t('gp.kundenart.verbraucher')}</option></select></label>
        {/if}
      </div>
      <label class="field"><span>{t('gp.strasse')}</span><input bind:value={f.strasse} autocomplete="off" /></label>
      <div class="paar">
        <label class="field"><span>{t('gp.plz')}</span><input bind:value={f.plz} autocomplete="off" /></label>
        <label class="field"><span>{t('gp.ort')}</span><input bind:value={f.ort} autocomplete="off" /></label>
      </div>
      <div class="paar">
        <label class="field"><span>{t('gp.land')}</span><input bind:value={f.land} maxlength="2" autocomplete="off" /></label>
        {#if f.land.trim().toUpperCase() !== 'DE' && f.land.trim()}
          <label class="field"><span>{t('gp.sitz')}</span><select bind:value={f.sitz}>{#each SITZ.slice(1) as x (x)}<option value={x}>{t(`gp.sitz.${x}` as Key)}</option>{/each}</select></label>
        {/if}
      </div>
      <div class="field">
        <label for="gp-ust">{t('gp.ust_idnr')}</label>
        <div class="mit-knopf">
          <input id="gp-ust" class="mono" bind:value={f.ust_idnr} oninput={() => (pruefung = null)} autocomplete="off" />
          <button type="button" class="btn" disabled={!f.ust_idnr.trim()} onclick={pruefen}>{t('gp.pruefen')}</button>
        </div>
        {#if pruefung}<p class="status" class:an={pruefung.ergebnis === 'bestaetigt'} class:attn={pruefung.ergebnis !== 'bestaetigt'} role="status">{t(`gp.pruefung.${pruefung.ergebnis}` as Key)}{pruefung.format_gueltig === false ? ` ${t('gp.pruefung.format')}` : ''}{pruefung.folge ? ` ${pruefung.folge}` : ''}</p>{/if}
      </div>
      <label class="field"><span>{t('gp.steuernummer')}</span><input bind:value={f.steuernummer} autocomplete="off" /></label>
      <div class="paar">
        <label class="field"><span>{t('gp.email')}</span><input type="email" bind:value={f.email_rechnung} autocomplete="off" /></label>
        <label class="field"><span>{t('gp.ziel')}</span><input type="number" min="0" bind:value={f.zahlungsziel_tage} /></label>
      </div>
      {#if app.info?.mandantenart === 'juristische_person'}
        <label class="field"><span><span class="term" use:tip={t('je.beziehung.tip')}>{t('je.beziehung')}</span></span>
          <select bind:value={f.beziehung}>{#each ['', 'gesellschafter', 'geschaeftsfuehrer', 'nahestehende_person'] as x (x)}<option value={x}>{t(x ? (`je.beziehung.${x}` as Key) : 'je.beziehung.keine')}</option>{/each}</select>
        </label>
      {/if}
      {#if rolle === 'kunde'}
        <div class="paar">
          <label class="field"><span>{t('gp.e_rechnung')}</span>
            <select bind:value={f.e_rechnung}>{#each ['', 'zugferd', 'xrechnung', 'pdf'] as x (x)}<option value={x}>{t(x ? (`re.format.${x}` as Key) : 'gp.e_rechnung.abgeleitet')}</option>{/each}</select>
          </label>
          <label class="field"><span>{t('gp.leitweg_id')}</span><input class="mono" bind:value={f.leitweg_id} autocomplete="off" /></label>
        </div>
      {/if}
    </form>
    {#if p && rolle === 'lieferant'}
      <div class="unter" data-testid="kuenstler">
        <label class="check"><input type="checkbox" bind:checked={kue.kuenstler} onchange={kuenstlerSetzen} /> <span class="term" use:tip={t('vw.v3.gp.kuenstler.tip')}>{t('vw.v3.gp.kuenstler')}</span></label>
        {#if kue.kuenstler}
          <label class="field"><span>{t('vw.v3.gp.art')}</span>
            <select bind:value={kue.art} onchange={kuenstlerSetzen}>{#each ARTEN as x (x)}<option value={x}>{t(`vw.v3.gp.art.${x}` as Key)}</option>{/each}</select>
          </label>
          {#if !['natuerliche_person', 'gbr'].includes(kue.art)}<p class="quiet small">{t('vw.v3.gp.zaehlt_nicht')}</p>{/if}
        {/if}
      </div>
    {/if}
    <Warnungen {warnungen} />
    <Refusal {error} />
    {#if p}
      {#if p.rechnungen?.length}
        <h3>{t('ein.tab.rechnungen')}</h3>
        <ul class="rows">{#each p.rechnungen as r (r.rechnung_id)}<li class="row static zwei-spalten"><a href={'#/einnahmen/rechnungen/' + r.rechnung_id}>{r.nummer ?? t('re.ohne_nummer')} · {t(`re.zustand.${r.zustand}` as Key)}</a><span class="betrag">{geld(r.brutto)}</span></li>{/each}</ul>
      {/if}
      {#if p.offene_posten?.length}
        <h3>{t('gp.offene_posten')}</h3>
        <ul class="rows">{#each p.offene_posten as o (o.posten_id)}<li class="row static zwei-spalten"><a href={'#/auswertungen/offene-posten/' + o.posten_id}>{o.text}</a><span class="betrag">{geld(o.rest)}</span></li>{/each}</ul>
      {/if}
      {#if p.buchungen?.length}
        <h3>{t('gp.buchungen')}</h3>
        <ul class="rows">{#each p.buchungen as b (b.buchung_id)}<li class="row static zwei-spalten"><a href={'#/auswertungen/journal/' + b.buchung_id}>{b.nummer} · {datum(b.datum)} · {b.text}</a><span class="betrag">{geld(b.betrag)}</span></li>{/each}</ul>
      {/if}
    {/if}
    {#snippet foot()}
      {#if p && !p.archiviert_am}<button type="button" class="btn quiet-btn" onclick={archivieren}>{t('gp.archivieren')}</button>{/if}
      <a class="btn" href={'#' + basis}>{t('aktion.abbrechen')}</a>
      <button type="submit" form="gp-form" class="btn primary" disabled={busy}>{t('aktion.speichern')}</button>
    {/snippet}
  </Sheet>
{/if}

<style>
  .unter {
    margin-top: var(--s4);
  }
  .mit-knopf {
    display: flex;
    gap: var(--s2);
  }
  .mit-knopf input {
    flex: 1;
    min-width: 0;
  }
  .zwei-spalten {
    grid-template-columns: minmax(0, 1fr) auto;
  }
  .quiet-btn {
    margin-right: auto;
  }
</style>
