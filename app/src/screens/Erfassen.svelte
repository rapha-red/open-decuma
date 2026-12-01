<script lang="ts">
  import Glosse from '../lib/Glosse.svelte'
  // The capture form (`#/eingang/neu`): Belegdaten typed with the document beside the fields, one
  // line per tax rate, "Das ist eine Erstattung" and "Wie bezahlt?". Without a document the
  // product writes an Eigenbeleg with the Begründung. "Passt, buchen" books through
  // `buchung.record`; the toast offers "Rückgängig" (a Storno) for 10 seconds. With `umsatz` (from
  // the Abgleich) the Beleg is paid by that Bankumsatz: "Wie bezahlt?" is the Bankkonto and the
  // capture goes through `bank_transaction.assign`, which links it.
  import { command, query, type Warnung } from '../lib/api'
  import { zaehlen } from '../lib/app.svelte'
  import { t, datum } from '../lib/i18n.svelte'
  import { go, route } from '../lib/router.svelte'
  import { toast } from '../lib/toast.svelte'
  import { heute } from '../lib/mandant'
  import { tip } from '../lib/tip'
  import { liste as laden } from '../lib/liste'
  import { cent, dezimal, kategorien, fragtErhalten, fragtVorab, fragtArt, tagVorschlag, zahlungFolgt, fragtSteuerfrei, fragtAnteil, zurueck, type Bezahlt, type Beleg, type Kategorie } from '../lib/buch'
  import type { Key } from '../lib/strings'
  import Sheet from '../lib/Sheet.svelte'
  import Dokument from '../lib/Dokument.svelte'
  import Refusal from '../lib/Refusal.svelte'
  import WieBezahlt from '../lib/WieBezahlt.svelte'
  import Warnungen from '../lib/Warnungen.svelte'
  import Zeilen, { frageOffen, leereZeile, mitVorschlag, mitVorsteuer, weitereAngaben, zeileEingabe, zeilenAus, type Zeile } from '../lib/Zeilen.svelte'

  type Bestellt = 'service' | 'goods' | 'intangible_asset' | 'equipment' | 'machinery' | 'building' | 'land'
  const BESTELLT: Bestellt[] = ['service', 'goods', 'intangible_asset', 'equipment', 'machinery', 'building', 'land']
  const belegId = route.query.beleg
  const vorgangId = route.query.vorgang
  const umsatzId = route.query.umsatz
  const schliessen = zurueck('/eingang')
  let beleg = $state<Beleg | null>(null)
  let liste = $state<Kategorie[]>([])
  // A Beleg not read yet leaves the Belegdatum empty: today would be a guess that looks like a reading.
  const f = $state({ aussteller: '', belegdatum: belegId ? '' : heute(), leistungsdatum: '', erhalten: '', rechnungsnummer: '', erstattung: false, bezahlt: (umsatzId ? 'bank' : 'noch_offen') as Bezahlt, empfaenger: '', zweck: '', begruendung: '', warten: false, anzahlung: false, bestellt: 'service' as Bestellt, abgesetzt: '', geschenkAn: '', streu: false, berufskleidung: null as boolean | null })
  let zeilen = $state<Zeile[]>([leereZeile()])
  // Paid before a supply in a later month: the period the person chose, asked by the refusal.
  let vorab = $state<'payment' | 'supply' | undefined>(undefined)
  // The invoice of an expense booked before it: its case, or null for an expense of its own.
  let folgt = $state<string | null | undefined>(undefined)
  let anteil = $state<'full' | 'partial' | 'none' | undefined>(undefined)
  const steuerfrei = () => command('master_data.set_from', { valid_from: `${(f.leistungsdatum || heute()).slice(0, 4)}-01-01`, exempt_turnover: true }).then(() => toast(t('steuerfrei.gespeichert')), (x) => (error = x))
  let art = $state<'goods' | 'service' | undefined>(undefined)
  let error = $state<unknown>(null)
  let warnungen = $state<Warnung[]>([])
  let busy = $state(false)

  // The Geschäftspartner of the Beleg: a known one, or one created from the Belegdaten on request.
  const NEU = 'neu'
  let partner = $state<{ business_partner_id: string; name: string }[]>([])
  let partnerId = $state('')
  laden<{ business_partner_id: string; name: string }>('business_partner.list', { filter: { archived: ['nein'] }, sort: 'name', seite: 1, pro: 500 }).then((r) => (partner = r.rows), () => {})
  async function partnerVon(): Promise<string | undefined> {
    if (partnerId !== NEU) return partnerId || undefined
    const p = await command('business_partner.create', { roles: ['lieferant'], name: f.aussteller.trim() } as never)
    partnerId = p.business_partner_id
    return partnerId
  }

  // The Belegdaten already stored for the Beleg (read or typed before) fill the form; the
  // Kategorie the Vorschlag of the Vorgang proposes stands preselected where none was read.
  if (belegId)
    Promise.all([query('beleg.get', { beleg_id: belegId }), vorgangId ? query('case.get', { case_id: vorgangId }).catch(() => null) : null]).then(([b, v]) => {
      beleg = b
      const fd = b.belegdaten?.felder
      if (!fd) return
      const text = (x: { wert: unknown } | null | undefined) => (x?.wert == null ? '' : String(x.wert))
      f.aussteller = text(fd.aussteller)
      f.belegdatum = text(fd.belegdatum) || f.belegdatum
      f.leistungsdatum = text(fd.leistungsdatum)
      f.rechnungsnummer = text(fd.rechnungsnummer)
      const z = mitVorschlag(zeilenAus(fd), v?.proposal?.erfassung.belegdaten.rows)
      if (z.length) zeilen = z
    }, (e) => (error = e))
  $effect(() => {
    kategorien(f.belegdatum || undefined).then((k) => (liste = k), (e) => (error = e))
  })

  async function buchen(e: SubmitEvent) {
    e.preventDefault()
    busy = true
    error = null
    warnungen = []
    try {
      const erfassung = {
        business_partner_id: await partnerVon(),
        beleg_id: belegId,
        case_id: folgt ?? vorgangId,
        prepayments: folgt === null ? [] : undefined,
        eigenbeleg: belegId ? undefined : { rationale: f.begruendung.trim(), empfaenger: f.empfaenger.trim(), zweck: f.zweck.trim() },
        belegdaten: {
          ...weitereAngaben(beleg?.belegdaten?.felder),
          issuer: f.aussteller.trim() || undefined,
          belegdatum: f.belegdatum,
          leistungsdatum: f.leistungsdatum || undefined,
          rechnungsnummer: f.rechnungsnummer.trim() || undefined,
          rechnung_erhalten_am: (mitVorsteuer(zeilen, liste) && f.erhalten) || undefined,
          rows: zeilen.map((z) => (art === 'goods' ? { ...zeileEingabe(z), leistungsdatum: f.leistungsdatum || undefined, supply_from: undefined, supply_to: undefined } : zeileEingabe(z))),
        },
        erstattung: f.erstattung,
        paid: f.bezahlt,
        auf_berichtigung_warten: f.warten || undefined,
        prepayment_for: belegId && f.anzahlung ? f.bestellt : undefined,
        deducted_on_invoice: cent(f.abgesetzt) ? dezimal(cent(f.abgesetzt)!) : undefined,
        prepaid_period: vorab,
        supply_kind: art,
        input_tax_share: anteil,
        gift: zeilen.some((z) => z.kategorie === 'geschenk') ? { recipient: f.geschenkAn.trim(), scatter_items: f.streu } : undefined,
        typical_work_clothing: zeilen.some((z) => z.kategorie === 'kleidung') ? (f.berufskleidung ?? undefined) : undefined,
      }
      if (umsatzId) {
        const z = await command('bank_transaction.assign', { bank_transaction_id: umsatzId, erfassung }, { idempotencyKey: crypto.randomUUID() })
        zaehlen()
        toast([t('abgleich.zugeordnet'), ...(z.warnings ?? []).map((w) => w.text)].join(' '))
        go(schliessen.slice(1))
        return
      }
      const r = await command('buchung.record', erfassung)
      zaehlen()
      const id = r.buchung_id
      if (!id) {
        toast([t('toast.rueckfrage'), ...(r.warnings ?? []).map((w) => w.text)].join(' '))
        go(schliessen.slice(1))
        return
      }
      // The warnings of the Command come with the confirmation, as they arrived.
      toast([t('toast.gebucht'), ...(r.warnings ?? []).map((w) => w.text)].join(' '), async () => {
        try {
          await command('buchung.storno', { buchung_id: id }, { begruendung: t('rueckgaengig.begruendung') })
          zaehlen()
          toast(t('toast.rueckgaengig.ok'))
        } catch (err) {
          toast(err instanceof Error ? err.message : String(err))
        }
      })
      if (r.warnings?.length) warnungen = r.warnings
      go(schliessen.slice(1))
    } catch (err) {
      error = err
    } finally {
      busy = false
    }
  }
</script>

<Sheet title={t('erfassen.titel')} sub={belegId ? t('erfassen.sub.beleg') : t('erfassen.sub.eigenbeleg')} close={schliessen} trail={[[t('nav.eingang'), schliessen]]} wide>
  <form id="erfassen" class="vorgang" onsubmit={buchen}>
    {#if belegId}
      {#if beleg}<Dokument seiten={beleg.pages} name={`beleg-${beleg.number}`} />{:else}<div class="dokument"></div>{/if}
    {/if}
    <div class:breit={!belegId}>
      <label class="field"><span><Glosse text={t('beleg.feld.aussteller')} imLink /></span><input bind:value={f.aussteller} autocomplete="off" /></label>
      {#if partner.length || f.aussteller.trim()}
        <label class="field">
          <span>{t('erfassen.partner')}</span>
          <select bind:value={partnerId}>
            <option value="">{t('erfassen.partner.keiner')}</option>
            {#each partner as p (p.business_partner_id)}<option value={p.business_partner_id}>{p.name}</option>{/each}
            {#if f.aussteller.trim()}<option value={NEU}>{t('erfassen.partner.neu', { name: f.aussteller.trim() })}</option>{/if}
          </select>
        </label>
      {/if}
      <div class="satz zwei">
        <label class="field"><span><Glosse text={t('beleg.feld.belegdatum')} imLink /></span><input type="date" bind:value={f.belegdatum} required /></label>
        <label class="field"><span><Glosse text={t('beleg.feld.leistungsdatum')} imLink /></span><input type="date" bind:value={f.leistungsdatum} /></label>
      </div>
      {#if !f.leistungsdatum && tagVorschlag(error)}<div class="actions left" style="margin-bottom: var(--s4)"><button type="button" class="btn small" data-testid="leistung-vorschlag" use:tip={t('leistung.vorschlag.tip')} onclick={() => (f.leistungsdatum = tagVorschlag(error)!)}>{t('leistung.vorschlag.tag', { tag: datum(tagVorschlag(error)!) })}</button></div>{/if}
      {#if zahlungFolgt(error)}<div class="actions left" style="margin-bottom: var(--s4)" data-testid="invoice-follows"><button type="button" class="btn small" aria-pressed={!!folgt} onclick={() => (folgt = zahlungFolgt(error))}>{t('folgt.ja')}</button><button type="button" class="btn small" aria-pressed={folgt === null} onclick={() => (folgt = null)}>{t('folgt.nein')}</button></div>{/if}
      {#if fragtSteuerfrei(error)}<div class="actions left" style="margin-bottom: var(--s4)" data-testid="exempt-turnover"><button type="button" class="btn small" onclick={steuerfrei}>{t('steuerfrei.ja')}</button></div>{/if}
      {#if (fragtAnteil(error) || anteil)}<div class="actions left" style="margin-bottom: var(--s4)" data-testid="input-tax-share">{#each ['full', 'partial', 'none'] as const as x (x)}<button type="button" class="btn small" aria-pressed={anteil === x} onclick={() => (anteil = x)}>{t(`anteil.${x}`)}</button>{/each}</div>{/if}
      {#if fragtArt(error) || art}<div class="actions left" style="margin-bottom: var(--s4)" data-testid="supply-kind"><button type="button" class="btn small" aria-pressed={art === 'service'} onclick={() => (art = 'service')}>{t('art.dienstleistung')}</button><button type="button" class="btn small" aria-pressed={art === 'goods'} onclick={() => ((art = 'goods'), (f.leistungsdatum = ''))}>{t('art.ware')}</button>{#if art === 'goods'}<p class="quiet small">{t('art.ware.tag')}</p>{/if}</div>{/if}
      {#if fragtVorab(error)}<div class="actions left" style="margin-bottom: var(--s4)" data-testid="vorab"><button type="button" class="btn small" aria-pressed={vorab === 'payment'} onclick={() => (vorab = 'payment')}>{t('vorab.zahlung')}</button><button type="button" class="btn small" aria-pressed={vorab === 'supply'} onclick={() => (vorab = 'supply')}>{t('vorab.leistung')}</button></div>{/if}
      {#if mitVorsteuer(zeilen, liste) && (f.erhalten || fragtErhalten(error))}
        <label class="field"><span use:tip={t('beleg.feld.rechnung_erhalten_am.tip')}>{t('beleg.feld.rechnung_erhalten_am')}</span><input type="date" bind:value={f.erhalten} required /></label>
        {#if !f.erhalten && f.belegdatum}<div class="actions left" style="margin-bottom: var(--s4)"><button type="button" class="btn small" data-testid="erhalten-vorschlag" use:tip={t('erfassen.erhalten.vorschlag.tip')} onclick={() => (f.erhalten = f.belegdatum)}>{t('erfassen.erhalten.vorschlag')}</button></div>{/if}
      {/if}
      <label class="field"><span>{t('beleg.feld.rechnungsnummer')}</span><input bind:value={f.rechnungsnummer} autocomplete="off" /></label>
      <Zeilen bind:zeilen {liste} id="erf" />
      {#if zeilen.some((z) => z.kategorie === 'geschenk')}
        <label class="field" data-testid="geschenk-empfaenger"><span title={t('erfassen.geschenk.empfaenger.tip')}>{t('erfassen.geschenk.empfaenger')}</span><input bind:value={f.geschenkAn} disabled={f.streu} required={!f.streu} autocomplete="off" /></label>
        <label class="check"><input type="checkbox" bind:checked={f.streu} /><span>{t('erfassen.geschenk.streu')}</span></label>
      {/if}
      {#if zeilen.some((z) => z.kategorie === 'kleidung')}
        <fieldset class="choice" data-testid="berufskleidung"><legend>{t('erfassen.kleidung')}</legend>
          <label class="option" class:on={f.berufskleidung === true}><input type="radio" name="berufskleidung" checked={f.berufskleidung === true} onchange={() => (f.berufskleidung = true)} required /><span>{t('je.angabe.ja')}</span></label>
          <label class="option" class:on={f.berufskleidung === false}><input type="radio" name="berufskleidung" checked={f.berufskleidung === false} onchange={() => (f.berufskleidung = false)} /><span>{t('je.angabe.nein')}</span></label>
        </fieldset>
      {/if}
      <label class="check"><input type="checkbox" bind:checked={f.erstattung} /><span>{t('erfassen.erstattung')}</span></label>
      <p class="quiet">{t('erfassen.erstattung.zeile')}</p>
      <WieBezahlt bind:value={f.bezahlt} disabled={!!umsatzId} />
      {#if belegId}
        <label class="check"><input type="checkbox" bind:checked={f.anzahlung} data-testid="anzahlung" /><span>{t('erfassen.anzahlung')}</span></label>
        {#if f.anzahlung}
          <p class="quiet">{t('erfassen.anzahlung.l')}</p>
          <label class="field"><span>{t('erfassen.anzahlung.was')}</span>
            <select bind:value={f.bestellt} data-testid="bestellt">
              {#each BESTELLT as k (k)}<option value={k}>{t(`erfassen.anzahlung.${k}` as Key)}</option>{/each}
            </select>
          </label>
        {:else}
          <label class="field"><span>{t('erfassen.abgesetzt')}</span><input inputmode="decimal" bind:value={f.abgesetzt} placeholder="0,00" /></label>
        {/if}
        <label class="check"><input type="checkbox" bind:checked={f.warten} data-testid="warten" /><span>{t('erfassen.warten')}</span></label>
        {#if f.warten}<p class="quiet">{t('erfassen.warten.l')}</p>{/if}
      {/if}
      {#if !belegId}
        <fieldset>
          <legend><Glosse text={t('eigenbeleg.titel')} imLink /></legend>
          <p class="quiet">{t('eigenbeleg.zeile')}</p>
          <label class="field"><span>{t('eigenbeleg.empfaenger')}</span><input bind:value={f.empfaenger} required /></label>
          <label class="field"><span>{t('eigenbeleg.zweck')}</span><input bind:value={f.zweck} required /></label>
          <label class="field"><span>{t('eigenbeleg.begruendung')}</span><textarea bind:value={f.begruendung} required rows="2"></textarea></label>
        </fieldset>
      {/if}
      <Warnungen {warnungen} />
      <Refusal {error} />
    </div>
  </form>
  {#snippet foot()}
    <button type="submit" form="erfassen" class="btn primary" disabled={busy || frageOffen(zeilen, liste)}>{t('karte.passt')}</button>
  {/snippet}
</Sheet>
