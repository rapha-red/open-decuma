<script lang="ts">
  import Glosse from '../lib/Glosse.svelte'
  import { untrack } from 'svelte'
  // Kunden (`#/einnahmen/kunden`) and Lieferanten (`#/ausgaben/lieferanten`): one list of
  // Geschäftspartner per role, a row opens its form with its Rechnungen, Offene Posten and
  // Buchungen; "neu" is the empty form and "import" the CSV import with mapping and preview.
  import { command, query, type Schemas, type Warnung } from '../lib/api'
  import { t, datum } from '../lib/i18n.svelte'
  import { go } from '../lib/router.svelte'
  import { app } from '../lib/app.svelte'
  import { tip } from '../lib/tip'
  import { toast } from '../lib/toast.svelte'
  import { geld, ibanText } from '../lib/buch'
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
    { key: 'number', label: t('gp.nummer'), sort: true, value: (p) => p.number ?? '' },
    { key: 'city', label: t('gp.ort'), value: (p) => [p.postal_code, p.city].filter(Boolean).join(' ') + (p.land !== 'DE' ? ` · ${p.land}` : '') },
    { key: 'sitz', label: t('gp.sitz'), hidden: true, options: SITZ.map((x) => [x, t(`gp.sitz.${x}` as Key)]), value: () => '' },
    { key: 'email_invoice', label: t('gp.email'), value: (p) => p.email_invoice ?? '' },
  ])
  let reload = $state(0)
  $effect(() => {
    if (!id) untrack(() => reload++)
  })

  // ---- the form: empty for "neu", filled for a record ----
  const leer = () => ({ name: '', number: '', street: '', postal_code: '', city: '', land: 'DE', sitz: 'inland', email_invoice: '', ust_idnr: '', steuernummer: '', zahlungsziel_tage: '', customer_number: '', cash_discount_percent: '', kundenart: 'unternehmer', leitweg_id: '', e_rechnung: '', beziehung: '' })
  let f = $state(leer())
  // Proof of the business status of a Kunde outside the EU (§ 3a UStG, Abschnitt 3a.2 Abs. 11 UStAE).
  let nachweis = $state({ kind: '', date: '' })
  const drittlandUnternehmer = $derived(rolle === 'kunde' && f.kundenart === 'unternehmer' && (f.land.trim().toUpperCase() || 'DE') !== 'DE' && f.sitz === 'drittland')
  let p = $state<Schemas['PartnerAkte'] | null>(null)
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
    p = null
    const gesucht = id
    // The form shows once the record has arrived, so nothing typed before is overwritten by it.
    query('business_partner.get', { business_partner_id: id! }).then(
      (r) => {
        if (gesucht !== id) return
        if (rolle === 'lieferant') query('business_partner.get_kuenstler', { business_partner_id: id! }).then((k) => (kue = { kuenstler: k.kuenstler, art: k.kind ?? 'natuerliche_person' }), () => {})
        p = r as typeof p
        f = { ...leer(), ...Object.fromEntries(Object.entries(r).map(([k, v]) => [k, v == null ? '' : String(v)])), kundenart: r.customer_kind ?? 'unternehmer' }
        nachweis = { kind: r.business_status_proof?.kind ?? '', date: r.business_status_proof?.date ?? '' }
      },
      (e) => (error = e),
    )
  })
  // Künstler or Publizist (Künstlersozialabgabe): saved at once, with the legal form that may exclude it.
  const ARTEN = ['natuerliche_person', 'gbr', 'juristische_person', 'ohg', 'kg', 'verwertungsgesellschaft'] as const
  let kue = $state<{ kuenstler: boolean; art: (typeof ARTEN)[number] }>({ kuenstler: false, art: 'natuerliche_person' })
  const kuenstlerSetzen = () =>
    command('business_partner.mark_as_kuenstler', { business_partner_id: p!.business_partner_id, kuenstler: kue.kuenstler, kind: kue.art }).then(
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
      number: opt(f.number),
      street: opt(f.street),
      postal_code: opt(f.postal_code),
      city: opt(f.city),
      land: f.land.trim().toUpperCase() || 'DE',
      sitz: (f.land.trim().toUpperCase() || 'DE') === 'DE' ? 'inland' : f.sitz,
      email_invoice: opt(f.email_invoice),
      ust_idnr: opt(f.ust_idnr),
      steuernummer: opt(f.steuernummer),
      zahlungsziel_tage: f.zahlungsziel_tage === '' ? undefined : Number(f.zahlungsziel_tage),
      customer_number: p || f.customer_number.trim() ? f.customer_number.trim() : undefined,
      cash_discount_percent: opt(f.cash_discount_percent.replace(',', '.')),
      kundenart: rolle === 'kunde' ? (f.kundenart as 'unternehmer' | 'verbraucher' | 'juristische_person_ohne_unternehmen' | 'unbekannt') : undefined,
      // "kein Nachweis" removes a stored proof; a kind without its date is not sent.
      ...(drittlandUnternehmer && nachweis.kind && nachweis.date ? { business_status_proof: { kind: nachweis.kind as 'authority_certificate' | 'other', date: nachweis.date } } : drittlandUnternehmer && !nachweis.kind ? { business_status_proof: null } : {}),
      leitweg_id: rolle === 'kunde' ? opt(f.leitweg_id) : undefined,
      e_rechnung: rolle === 'kunde' ? f.e_rechnung || undefined : undefined,
      beziehung: f.beziehung || (p?.beziehung ? 'keine' : undefined),
    } as Record<string, unknown>
    try {
      const r = p
        ? await command('business_partner.update', { business_partner_id: p.business_partner_id, ...eingabe })
        : await command('business_partner.create', { roles: [rolle], ...eingabe })
      toast(t('gp.gespeichert'))
      if (r.warnings?.length) {
        warnungen = r.warnings
        if (!p) go(`${basis}/${r.business_partner_id}`)
      } else go(basis)
    } catch (err) {
      error = err
    } finally {
      busy = false
    }
  }
  let pruefung = $state<{ result: string; folge?: string | null; format_gueltig?: boolean | null } | null>(null)
  async function pruefen() {
    error = null
    try {
      pruefung = await command('ust_idnr.check', { ust_idnr: f.ust_idnr.trim(), business_partner_id: p?.business_partner_id })
    } catch (err) {
      error = err
    }
  }
  // Bank account (ADR 0052): its own administration Command with a reason, never part of the form.
  let bank = $state<{ offen: boolean; iban: string; bic: string; grund: string }>({ offen: false, iban: '', bic: '', grund: '' })
  // Its refusal (a bad IBAN) stands at its form, not at the bottom of the drawer.
  let bankError = $state<unknown>(null)
  async function bankSpeichern(e: SubmitEvent) {
    e.preventDefault()
    bankError = null
    try {
      const r = await command('business_partner.set_bank_details', { business_partner_id: p!.business_partner_id, iban: opt(bank.iban) ?? null, bic: opt(bank.bic) }, { begruendung: bank.grund.trim() })
      p = { ...p!, iban: r.iban, bic: r.bic }
      bank = { offen: false, iban: '', bic: '', grund: '' }
      toast(t('gp.bank.gespeichert'))
    } catch (err) {
      bankError = err
    }
  }
  async function archivieren() {
    try {
      await command('business_partner.archive', { business_partner_id: p!.business_partner_id })
      toast(t('gp.archiviert'))
      go(basis)
    } catch (err) {
      error = err
    }
  }
</script>

<Table label={titel} columns={cols} liste="business_partner.list" csv={rolle === 'kunde' ? 'kunden.csv' : 'lieferanten.csv'} fest={{ role: [rolle], archived: ['nein'] }} {reload}>
  {#snippet cell(r, c)}
    {#if c.key === 'name'}<a href={`#${basis}/${r.business_partner_id}`}>{r.name}</a>{:else}<Glosse text={c.value(r)} />{/if}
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
    {#if id === 'neu' || p}
    <form id="gp-form" onsubmit={speichern}>
      <label class="field"><span>{t('gp.name')}</span><input bind:value={f.name} required autocomplete="off" /></label>
      <div class="paar">
        <label class="field"><span>{t('gp.nummer')}</span><input bind:value={f.number} autocomplete="off" /></label>
        {#if rolle === 'kunde'}
          <label class="field"><span>{t('gp.kundenart')}</span><select bind:value={f.kundenart}><option value="unternehmer">{t('gp.kundenart.unternehmer')}</option><option value="verbraucher">{t('gp.kundenart.verbraucher')}</option><option value="juristische_person_ohne_unternehmen">{t('lo.kundenart.jp')}</option><option value="unbekannt">{t('gp.kundenart.unbekannt')}</option></select></label>
        {/if}
      </div>
      <label class="field"><span>{t('gp.strasse')}</span><input bind:value={f.street} autocomplete="off" /></label>
      <div class="paar">
        <label class="field"><span>{t('gp.plz')}</span><input bind:value={f.postal_code} autocomplete="off" /></label>
        <label class="field"><span>{t('gp.ort')}</span><input bind:value={f.city} autocomplete="off" /></label>
      </div>
      <div class="paar">
        <label class="field"><span>{t('gp.land')}</span><input bind:value={f.land} maxlength="2" autocomplete="off" /></label>
        {#if f.land.trim().toUpperCase() !== 'DE' && f.land.trim()}
          <label class="field"><span>{t('gp.sitz')}</span><select bind:value={f.sitz}>{#each SITZ.slice(1) as x (x)}<option value={x}>{t(`gp.sitz.${x}` as Key)}</option>{/each}</select></label>
        {/if}
      </div>
      {#if drittlandUnternehmer}
        <div class="paar">
          <label class="field"><span use:tip={t('lo.nachweis.tip')}>{t('lo.nachweis')}</span><select bind:value={nachweis.kind} data-testid="gp-nachweis"><option value="">{t('lo.nachweis.keiner')}</option><option value="authority_certificate">{t('lo.nachweis.authority_certificate')}</option><option value="other">{t('lo.nachweis.other')}</option></select></label>
          <label class="field"><span>{t('lo.nachweis.datum')}</span><input type="date" bind:value={nachweis.date} /></label>
        </div>
      {/if}
      <div class="field">
        <label for="gp-ust">{t('gp.ust_idnr')}</label>
        <div class="mit-knopf">
          <input id="gp-ust" class="mono" bind:value={f.ust_idnr} oninput={() => (pruefung = null)} autocomplete="off" />
          <button type="button" class="btn" disabled={!f.ust_idnr.trim()} onclick={pruefen}>{t('gp.pruefen')}</button>
        </div>
        {#if pruefung}<p class="status" class:an={pruefung.result === 'bestaetigt'} class:attn={pruefung.result !== 'bestaetigt'} role="status">{t(`gp.pruefung.${pruefung.result}` as Key)}{pruefung.format_gueltig === false ? ` ${t('gp.pruefung.format')}` : ''}{pruefung.folge ? ` ${pruefung.folge}` : ''}</p>{/if}
      </div>
      <label class="field"><span>{t('gp.steuernummer')}</span><input bind:value={f.steuernummer} autocomplete="off" /></label>
      <div class="paar">
        <label class="field"><span>{t('gp.email')}</span><input type="email" bind:value={f.email_invoice} autocomplete="off" /></label>
        <label class="field"><span>{t('gp.ziel')}</span><input type="number" min="0" bind:value={f.zahlungsziel_tage} /></label>
      </div>
      <div class="paar">
        <label class="field"><span>{t('gp.kundennummer')}</span><input bind:value={f.customer_number} maxlength="15" autocomplete="off" /></label>
        <label class="field"><span>{t('gp.skonto')}</span><input inputmode="decimal" bind:value={f.cash_discount_percent} autocomplete="off" /></label>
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
    {#if p}
      <div class="unter" data-testid="gp-bank">
        <h3><span class="term" use:tip={t('gp.bank.tip')}>{t('gp.bank')}</span></h3>
        {#if p.iban}<p class="mono">{ibanText(p.iban)}{p.bic ? ` · ${p.bic}` : ''}</p>{:else}<p class="quiet">{t('gp.bank.keine')}</p>{/if}
        {#if bank.offen}
          <form onsubmit={bankSpeichern}>
            <div class="paar">
              <label class="field"><span>IBAN</span><input class="mono" bind:value={bank.iban} autocomplete="off" /></label>
              <label class="field"><span>BIC</span><input class="mono" bind:value={bank.bic} maxlength="11" autocomplete="off" /></label>
            </div>
            <label class="field"><span>{t('gp.bank.grund')}</span><input bind:value={bank.grund} required placeholder={t('gp.bank.grund.ph')} autocomplete="off" /></label>
            <Refusal error={bankError} />
            <!-- The drawer's own Abbrechen/Speichern belong to the form above: these name what they do. -->
            <p class="actions left"><button type="submit" class="btn">{t('gp.bank.speichern')}</button><button type="button" class="link-btn" onclick={() => ((bank.offen = false), (bankError = null))}>{t('gp.bank.verwerfen')}</button></p>
          </form>
        {:else if !p.archived_at}
          <button type="button" class="btn" onclick={() => (bank = { offen: true, iban: p!.iban ?? '', bic: p!.bic ?? '', grund: '' })}>{t('gp.bank.aendern')}</button>
        {/if}
      </div>
    {/if}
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
    {:else if !error}<p class="quiet" role="status">{t('au.laedt')}</p>{/if}
    <Warnungen {warnungen} />
    <Refusal {error} />
    {#if p}
      {#if p.invoices?.length}
        <h3>{t('ein.tab.rechnungen')}</h3>
        <ul class="rows">{#each p.invoices as r (r.invoice_id)}<li class="row static zwei-spalten"><a href={'#/einnahmen/rechnungen/' + r.invoice_id}>{r.number ?? t('re.ohne_nummer')} · {t(`re.zustand.${r.state}` as Key)}</a><span class="betrag">{geld(r.brutto)}</span></li>{/each}</ul>
      {/if}
      {#if p.offene_posten?.length}
        <h3>{t('gp.offene_posten')}</h3>
        <ul class="rows">{#each p.offene_posten as o (o.open_item_id)}<li class="row static zwei-spalten"><a href={'#/auswertungen/offene-posten/' + o.open_item_id}>{o.text}</a><span class="betrag">{geld(o.remainder)}</span></li>{/each}</ul>
      {/if}
      {#if p.buchungen?.length}
        <h3>{t('gp.buchungen')}</h3>
        <ul class="rows">{#each p.buchungen as b (b.buchung_id)}<li class="row static zwei-spalten"><a href={'#/auswertungen/journal/' + b.buchung_id}>{b.number} · {datum(b.date)} · {b.text}</a><span class="betrag">{geld(b.amount)}</span></li>{/each}</ul>
      {/if}
    {/if}
    {#snippet foot()}
      {#if p && !p.archived_at}<button type="button" class="btn quiet-btn" onclick={archivieren}>{t('gp.archivieren')}</button>{/if}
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
