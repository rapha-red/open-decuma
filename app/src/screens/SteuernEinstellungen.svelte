<script lang="ts">
  // Steuern > Einstellungen as sentences: Umsatzsteuer, Besteuerungsart, Gewinnermittlung, Finanzamt and
  // Steuernummer (on the company card), the Land of the Finanzamt and the Dauerfristverlängerung
  // (master data with a valid-from date), the way, the Sondervorauszahlung of a monthly filer with
  // Dauerfristverlängerung, and the Meldungen transmitted under a value that changed since.
  import { command, query, type Schemas } from '../lib/api'
  import { t, datum } from '../lib/i18n.svelte'
  import { tip } from '../lib/tip'
  import { toast } from '../lib/toast.svelte'
  import { geld } from '../lib/buch'
  import { heute } from '../lib/mandant'
  import type { Key } from '../lib/strings'
  import { lesen, ausfuehren, type Einstellungen } from '../lib/steuern'
  import Refusal from '../lib/Refusal.svelte'

  type Land = NonNullable<Schemas['StammdatenAmTag']['finanzamt_land']>
  const LAENDER: Land[] = ['BW', 'BY', 'BE', 'BB', 'HB', 'HH', 'HE', 'MV', 'NI', 'NW', 'RP', 'SL', 'SN', 'ST', 'SH', 'TH']
  let e = $state<Einstellungen | null>(null)
  let stand = $state<Schemas['StammdatenAmTag'] | null>(null)
  let dfvSeit = $state<string | null>(null)
  /** The first tax year the adviser setting applies from, from the history of the master data. */
  let beraterSeit = $state<string | null>(null)
  let beraterAb = $state(String(Number(heute().slice(0, 4)) - 1))
  /** The first day the Mandant files a Voranmeldung: a Land entered for the first time applies from then. */
  let erstesVaz = $state<string | null>(null)
  /** The year the GWG setting applies from (null: the default, no Abgang) and the Bundesfinanzamtsnummer. */
  let gwgSeit = $state<string | null>(null)
  /** The year a later "no Abgang" applies from (after an earlier "as Abgang"). */
  let gwgAusSeit = $state<string | null>(null)
  let gwgAb = $state(String(Number(heute().slice(0, 4)) - 1))
  let bufa = $state('')
  let bufaGespeichert = $state<string | null>(null)
  // The Finanzämter of ELSTER the field offers (test Finanzämter left out) and the name of the one entered.
  let aemter = $state<Schemas['TaxOffice'][]>([])
  query('tax_office.list', {}).then((x) => (aemter = x.tax_offices.filter((f) => !f.test)), () => {})
  const bufaName = $derived(aemter.find((f) => f.bufa_number === bufa.trim())?.name)
  let error = $state<unknown>(null)
  async function laden() {
    try {
      const [x, st, verlauf] = await Promise.all([lesen<Einstellungen>('steuern.einstellungen', {}), query('stammdaten.gueltig', { datum: heute() }), query('stammdaten.verlauf', {}).catch(() => null)])
      ;[e, stand] = [x, st]
      // the year the valid Dauerfristverlängerung started, from the history of the master data
      const alle = (verlauf ?? []) as { feld: string; wert: unknown; gueltig_ab: string; erfasst_am: string }[]
      erstesVaz = alle.filter((v) => v.feld === 'voranmeldungszeitraum').map((v) => v.gueltig_ab).sort()[0] ?? null
      const b = alle.filter((v) => v.feld === 'berater_fuer_erklaerungen' && v.gueltig_ab <= heute()).sort((a, b) => a.gueltig_ab.localeCompare(b.gueltig_ab)).at(-1)
      beraterSeit = b && b.wert === true ? b.gueltig_ab.slice(0, 4) : null
      const letzter = (feld: string) => alle.filter((v) => v.feld === feld).sort((a, b) => a.gueltig_ab.localeCompare(b.gueltig_ab) || a.erfasst_am.localeCompare(b.erfasst_am)).at(-1)
      const g = letzter('gwg_als_abgang')
      gwgSeit = g && g.wert === true ? g.gueltig_ab.slice(0, 4) : null
      gwgAusSeit = g && g.wert === false ? g.gueltig_ab.slice(0, 4) : null
      // A change for the same year corrects it (the newest entry wins).
      if (g) gwgAb = g.gueltig_ab.slice(0, 4)
      bufaGespeichert = (letzter('bundesfinanzamtsnummer')?.wert as string | undefined) ?? null
      bufa = bufaGespeichert ?? ''
      const eintraege = alle.filter((v) => v.feld === 'dauerfristverlaengerung' && v.gueltig_ab <= heute())
      dfvSeit = eintraege.sort((a, b) => a.gueltig_ab.localeCompare(b.gueltig_ab)).at(-1)?.gueltig_ab.slice(0, 4) ?? null
    } catch (x) {
      error = x
    }
  }
  laden()

  const ust = $derived(!e ? '' : e.kleinunternehmer ? t('einst.ust.klein') : e.voranmeldungszeitraum ? t(`einst.ust.${e.voranmeldungszeitraum}` as Key) : t('einst.offen'))
  const art = $derived(e?.besteuerungsart ? t(`wert.besteuerung.${e.besteuerungsart}` as Key) : t('einst.offen'))
  const fa = $derived(e?.finanzamt && e.steuernummer ? t('einst.fa.v', { fa: e.finanzamt, nr: e.steuernummer }) : e?.finanzamt || e?.steuernummer || t('einst.offen'))

  let busy = $state(false)
  async function setzen(p: Record<string, unknown>) {
    busy = true
    error = null
    try {
      await command('stammdaten.ab_setzen', p as Parameters<typeof command<'stammdaten.ab_setzen'>>[1])
      toast(t('toast.gespeichert'))
      await laden()
      return true
    } catch (x) {
      error = x
      return false
    } finally {
      busy = false
    }
  }
  const land = (v: string) => setzen({ gueltig_ab: stand?.finanzamt_land ? heute() : (erstesVaz ?? heute()), finanzamt_land: v })
  // The Bundesfinanzamtsnummer completes the Steuernummer of every year: entered for the first time, it applies from the first Voranmeldung on.
  function bufaSpeichern(ev: SubmitEvent) {
    ev.preventDefault()
    setzen({ gueltig_ab: bufaGespeichert ? heute() : (erstesVaz ?? heute()), bundesfinanzamtsnummer: bufa.trim() })
  }
  const gwg = (an: boolean) => setzen({ gueltig_ab: `${gwgAb}-01-01`, gwg_als_abgang: an })

  let svzAuf = $state(false)
  let svz = $state({ jahr: heute().slice(0, 4), betrag: '', angemeldet_am: heute() })
  async function svzSpeichern(ev: SubmitEvent) {
    ev.preventDefault()
    error = null
    try {
      await ausfuehren('sondervorauszahlung.erfassen', { jahr: Number(svz.jahr), betrag: svz.betrag.trim().replace(/\./g, ''), angemeldet_am: svz.angemeldet_am })
      toast(t('toast.gespeichert'))
      svzAuf = false
      await laden()
    } catch (x) {
      error = x
    }
  }
  type Gewinn = NonNullable<Einstellungen['gewinnermittlung']>
  const gewinn = (v: Gewinn) => setzen({ gueltig_ab: heute(), gewinnermittlung: v })
  const berater = (an: boolean) => setzen({ gueltig_ab: `${an ? beraterAb : heute().slice(0, 4)}-01-01`, berater_fuer_erklaerungen: an })
  const monatlichMitDfv = $derived(e?.voranmeldungszeitraum === 'monat' && stand?.dauerfristverlaengerung === true)
</script>

<Refusal {error} />
{#if e}
  <ul class="rows saetze">
    <li class="row">
      <span class="row-label">{t('einst.ust')}</span>
      <span class="row-value">{ust}</span>
      <a class="link-btn" href="#/konto/unternehmen/ust">{t('aktion.aendern')}</a>
    </li>
    <li class="row">
      <span class="row-label">{t('einst.art')}</span>
      <span class="row-value">{art}</span>
      <a class="link-btn" href="#/konto/unternehmen/ust">{t('aktion.aendern')}</a>
    </li>
    <li class="row">
      <span class="row-label"><span class="term" use:tip={t('einst.gewinn.tip')}>{t('einst.gewinn')}</span></span>
      {#if e.gewinnermittlung_vorschlag === 'bilanz'}
        <span class="row-value">{t('einst.gewinn.fest')}</span>
        <span></span>
      {:else}
        <label class="row-value">
          <span class="sr">{t('einst.gewinn')}</span>
          <select value={e.gewinnermittlung ?? ''} disabled={busy} onchange={(x) => gewinn(x.currentTarget.value as Gewinn)}>
            {#if !e.gewinnermittlung}<option value="">{t('einst.gewinn.offen')}</option>{/if}
            {#each ['einnahmenueberschuss', 'bilanz'] as const as g (g)}<option value={g}>{t(`wert.gewinn.${g}`)}</option>{/each}
          </select>
        </label>
        {#if !e.gewinnermittlung && e.gewinnermittlung_vorschlag}
          <button type="button" class="link-btn" disabled={busy} onclick={() => gewinn(e!.gewinnermittlung_vorschlag!)}>{t('einst.gewinn.vorschlag', { wert: t(`wert.gewinn.${e.gewinnermittlung_vorschlag}`) })}</button>
        {:else}
          <span></span>
        {/if}
      {/if}
    </li>
    <li class="row">
      <span class="row-label">{t('einst.fa')}</span>
      <span class="row-value">{fa}</span>
      <a class="link-btn" href="#/konto/unternehmen">{t('aktion.aendern')}</a>
    </li>
    <li class="row">
      <span class="row-label"><span class="term" use:tip={t('einst.land.tip')}>{t('einst.land')}</span></span>
      <label class="row-value">
        <span class="sr">{t('einst.land')}</span>
        <select value={stand?.finanzamt_land ?? ''} disabled={busy} onchange={(x) => land(x.currentTarget.value)}>
          {#if !stand?.finanzamt_land}<option value="">{t('einst.land.keins')}</option>{/if}
          {#each LAENDER as l}<option value={l}>{t(`land.${l}` as Key)}</option>{/each}
        </select>
      </label>
      <span></span>
    </li>
    <li class="row">
      <span class="row-label"><span class="term" use:tip={t('einst.bufa.tip')}>{t('einst.bufa')}</span></span>
      <form id="bufa-form" class="row-value" onsubmit={bufaSpeichern}>
        <label><span class="sr">{t('einst.bufa')}</span><input class="mono bufa" inputmode="numeric" pattern={'[0-9]{4}'} maxlength="4" placeholder={t('einst.bufa.ph')} aria-label={t('einst.bufa')} bind:value={bufa} list="finanzaemter" required /></label>
        <datalist id="finanzaemter">{#each aemter as f (f.bufa_number)}<option value={f.bufa_number}>{f.name}</option>{/each}</datalist>
        {#if bufaName}<span class="quiet small" data-testid="bufa-name">{bufaName}</span>{/if}
      </form>
      <button form="bufa-form" class="link-btn" aria-label={t('einst.bufa.speichern')} disabled={busy || bufa.trim() === (bufaGespeichert ?? '')}>{t('aktion.speichern')}</button>
    </li>
    <li class="row">
      <span class="row-label"><span class="term" use:tip={t('einst.dfv.tip')}>{t('einst.dfv')}</span></span>
      <span class="row-value" data-testid="dfv">{stand?.dauerfristverlaengerung ? t('einst.dfv.ja', { jahr: dfvSeit ?? '' }) : t('einst.dfv.nein')}</span>
      <a class="link-btn" href="#/steuern/verwaltung/antraege/dfv">{t('einst.dfv.antrag')}</a>
    </li>
    {#if monatlichMitDfv}
      <li class="row">
        <span class="row-label"><span class="term" use:tip={t('einst.svz.tip')}>{t('einst.svz')}</span></span>
        <span class="row-value">
          {#each e.sondervorauszahlungen as v (v.jahr + v.erfasst_am)}<span class="block">{t('einst.svz.v', { jahr: v.jahr, betrag: geld(v.betrag), datum: datum(v.angemeldet_am), in: v.abzug_in })}</span>{:else}{t('einst.svz.keine')}{/each}
        </span>
        <button type="button" class="link-btn" aria-expanded={svzAuf} onclick={() => (svzAuf = !svzAuf)}>{t('einst.svz.erfassen')}</button>
      </li>
      {#if svzAuf}
        <li>
          <form class="inline-form" onsubmit={svzSpeichern}>
            <label class="field"><span>{t('einst.svz.jahr')}</span><input type="number" min="2026" max="2100" bind:value={svz.jahr} required /></label>
            <label class="field"><span>{t('einst.svz.betrag')}</span><input inputmode="numeric" bind:value={svz.betrag} required /></label>
            <label class="field"><span>{t('einst.svz.am')}</span><input type="date" bind:value={svz.angemeldet_am} required /></label>
            <button class="btn primary">{t('aktion.speichern')}</button>
          </form>
        </li>
      {/if}
    {/if}
    <li class="row">
      <span class="row-label"><span class="term" use:tip={t('je.berater.tip')}>{t('je.berater')}</span></span>
      <span class="row-value" data-testid="berater">{beraterSeit ? t('je.berater.ja', { jahr: beraterSeit }) : t('je.berater.nein')}</span>
      {#if beraterSeit}
        <button type="button" class="link-btn" disabled={busy} onclick={() => berater(false)}>{t('je.berater.aus')}</button>
      {:else}
        <span class="inline">
          <label class="field"><span class="sr">{t('je.berater.ab')}</span><input type="number" min="2026" max="2100" aria-label={t('je.berater.ab')} bind:value={beraterAb} /></label>
          <button type="button" class="link-btn" disabled={busy} onclick={() => berater(true)}>{t('je.berater.setzen')}</button>
        </span>
      {/if}
    </li>
    <li class="row">
      <span class="row-label"><span class="term" use:tip={t('einst.gwg.tip')}>{t('einst.gwg')}</span></span>
      <span class="row-value" data-testid="gwg">{gwgSeit ? t('einst.gwg.ja', { jahr: gwgSeit }) : gwgAusSeit ? t('einst.gwg.nein.ab', { jahr: gwgAusSeit }) : t('einst.gwg.nein')}</span>
      <span class="inline">
        <label class="field"><span class="sr">{t('einst.gwg.ab')}</span><input type="number" min="2020" max="2100" aria-label={t('einst.gwg.ab')} bind:value={gwgAb} /></label>
        <button type="button" class="link-btn" disabled={busy} onclick={() => gwg(!gwgSeit)}>{t(gwgSeit ? 'einst.gwg.aus' : 'einst.gwg.an')}</button>
      </span>
    </li>
    <li class="row">
      <span class="row-label"><span class="term" use:tip={t('einst.weg.tip')}>{t('einst.weg')}</span></span>
      <span class="row-value">{t('einst.weg.v')}</span>
      <span></span>
    </li>
    <li class="row">
      <span class="row-label">{t('einst.erinnerung')}</span>
      <span class="row-value">{t('einst.erinnerung.v')}</span>
      <a class="link-btn" href="#/konto/du/benachrichtigungen">{t('aktion.aendern')}</a>
    </li>
    <li class="row">
      <span class="row-label">{t('einst.zahlung')}</span>
      <span class="row-value">{t('einst.zahlung.v')}</span>
      <a class="link-btn" href="#/steuern/verwaltung/zahlungen">{t('einst.zahlung.zu')}</a>
    </li>
  </ul>
  {#if e.unter_altem_wert.length}
    <section class="note attn alt">
      <p><strong><span class="term" use:tip={t('einst.alt.tip')}>{t('einst.alt')}</span></strong></p>
      <ul class="plain">
        {#each e.unter_altem_wert as a (a.meldung + a.version + a.feld)}
          <li><a href={`#/steuern/${a.meldung}`}>{t('einst.alt.v', { meldung: a.meldung, version: a.version, feld: a.feld, damals: String(a.damals), heute: String(a.heute) })}</a></li>
        {/each}
      </ul>
    </section>
  {/if}
{/if}

<style>
  .saetze .row {
    display: grid;
    grid-template-columns: minmax(0, 220px) minmax(0, 1fr) auto;
    gap: var(--s1) var(--s4);
    align-items: center;
  }
  .block {
    display: block;
  }
  .bufa {
    width: 12ch;
  }
  .inline-form {
    display: flex;
    flex-wrap: wrap;
    gap: var(--s3) var(--s4);
    align-items: flex-end;
    padding: var(--s3) 0 var(--s4);
    border-bottom: var(--hairline);
  }
  .alt {
    margin-top: var(--s5);
  }
  @media (max-width: 760px) {
    .saetze .row {
      grid-template-columns: minmax(0, 1fr) auto;
    }
    .saetze .row-value {
      grid-column: 1 / -1;
      grid-row: 2;
    }
  }
</style>
