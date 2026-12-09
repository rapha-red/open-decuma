<script lang="ts">
  // Steuern > Einstellungen as sentences: Umsatzsteuer, Besteuerungsart, Gewinnermittlung, Finanzamt and
  // Steuernummer (on the company card), the Land of the Finanzamt and the Dauerfristverlängerung
  // (master data with a valid-from date), the way, the Sondervorauszahlung of a monthly filer with
  // Dauerfristverlängerung, and the Meldungen transmitted under a value that changed since.
  import { command, query, type Schemas } from '../lib/api'
  import { t, datum } from '../lib/i18n.svelte'
  import { tip } from '../lib/tip'
  import { toast } from '../lib/toast.svelte'
  import { cent, eingabe, geld, typedNumber } from '../lib/buch'
  import { gewinnWarum, heute } from '../lib/mandant'
  import type { Key } from '../lib/strings'
  import { lesen, ausfuehren, type Einstellungen } from '../lib/steuern'
  import Refusal from '../lib/Refusal.svelte'
  import { app, infoLaden } from '../lib/app.svelte'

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
  /** Tax-free turnovers without the deduction of Vorsteuer (null: not stated), and the kind of the business. */
  let exempt = $state<boolean | null>(null)
  let art25 = $state('')
  let artGespeichert = $state('')
  let bufaGespeichert = $state<string | null>(null)
  // The Finanzämter of ELSTER the field offers (test Finanzämter left out) and the name of the one entered.
  let aemter = $state<Schemas['TaxOffice'][]>([])
  query('tax_office.list', {}).then((x) => (aemter = x.tax_offices.filter((f) => !f.test)), () => {})
  const bufaName = $derived(aemter.find((f) => f.bufa_number === bufa.trim())?.name)
  let error = $state<unknown>(null)
  async function laden() {
    try {
      const [x, st, verlauf] = await Promise.all([lesen<Einstellungen>('tax.settings', {}), query('master_data.valid', { date: heute() }), query('master_data.history', {}).catch(() => null)])
      ;[e, stand] = [x, st]
      // the year the valid Dauerfristverlängerung started, from the history of the master data
      const alle = (verlauf ?? []) as { feld: string; wert: unknown; valid_from: string; recorded_at: string }[]
      felder = alle
      erstesVaz = alle.filter((v) => v.feld === 'voranmeldungszeitraum').map((v) => v.valid_from).sort()[0] ?? null
      const b = alle.filter((v) => v.feld === 'berater_fuer_erklaerungen' && v.valid_from <= heute()).sort((a, b) => a.valid_from.localeCompare(b.valid_from)).at(-1)
      beraterSeit = b && b.wert === true ? b.valid_from.slice(0, 4) : null
      const letzter = (feld: string) => alle.filter((v) => v.feld === feld).sort((a, b) => a.valid_from.localeCompare(b.valid_from) || a.recorded_at.localeCompare(b.recorded_at)).at(-1)
      const g = letzter('gwg_als_abgang')
      gwgSeit = g && g.wert === true ? g.valid_from.slice(0, 4) : null
      gwgAusSeit = g && g.wert === false ? g.valid_from.slice(0, 4) : null
      // A change for the same year corrects it (the newest entry wins).
      if (g) gwgAb = g.valid_from.slice(0, 4)
      exempt = (letzter('exempt_turnover')?.wert as boolean | undefined) ?? null
      artGespeichert = (letzter('business_kind')?.wert as string | undefined) ?? ''
      art25 = artGespeichert
      bufaGespeichert = (letzter('bundesfinanzamtsnummer')?.wert as string | undefined) ?? null
      bufa = bufaGespeichert ?? ''
      const eintraege = alle.filter((v) => v.feld === 'dauerfristverlaengerung' && v.valid_from <= heute())
      dfvSeit = eintraege.sort((a, b) => a.valid_from.localeCompare(b.valid_from)).at(-1)?.valid_from.slice(0, 4) ?? null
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
      await command('master_data.set_from', p as Parameters<typeof command<'master_data.set_from'>>[1])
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
  const land = (v: string) => setzen({ valid_from: stand?.finanzamt_land ? heute() : (erstesVaz ?? heute()), finanzamt_land: v })
  // The Bundesfinanzamtsnummer completes the Steuernummer of every year: entered for the first time, it applies from the first Voranmeldung on.
  function bufaSpeichern(ev: SubmitEvent) {
    ev.preventDefault()
    setzen({ valid_from: bufaGespeichert ? heute() : (erstesVaz ?? heute()), bundesfinanzamtsnummer: bufa.trim() })
  }
  const gwg = (an: boolean) => setzen({ valid_from: `${gwgAb}-01-01`, gwg_als_abgang: an })

  let svzAuf = $state(false)
  let svz = $state({ jahr: heute().slice(0, 4), betrag: '', angemeldet_am: heute() })
  async function svzSpeichern(ev: SubmitEvent) {
    ev.preventDefault()
    error = null
    try {
      await ausfuehren('sondervorauszahlung.record', { year: Number(svz.jahr), amount: typedNumber(svz.betrag), angemeldet_am: svz.angemeldet_am })
      toast(t('toast.gespeichert'))
      svzAuf = false
      await laden()
    } catch (x) {
      error = x
    }
  }
  type Gewinn = NonNullable<Einstellungen['gewinnermittlung']>
  const gewinn = (v: Gewinn) => setzen({ valid_from: heute(), gewinnermittlung: v })
  const berater = (an: boolean) => setzen({ valid_from: `${an ? beraterAb : heute().slice(0, 4)}-01-01`, berater_fuer_erklaerungen: an })
  // The facts the yearly returns of a year depend on (frist.list asks for the missing ones): the kind
  // of activity per Betrieb (natürliche Person, Personengesellschaft), the Gewerbeertrag and a
  // Fehlbetrag festgestellt when there is a Gewerbebetrieb, and for a Verein whether it is
  // steuerbegünstigt and Unternehmer and the receipts of its wirtschaftliche Geschäftsbetriebe.
  // Each applies from 1 January of the year chosen.
  let felder = $state<{ feld: string; wert: unknown; valid_from: string; recorded_at: string }[]>([])
  let jj = $state(String(Number(heute().slice(0, 4)) - 1))
  const verein = $derived(app.info?.rechtsform === 'ev')
  const mitBetrieb = $derived(['natuerliche_person', 'personengesellschaft'].includes(app.info?.mandantenart ?? '') && !!app.info?.betriebe.length)
  const gewerblich = $derived(mitBetrieb && !!app.info?.betriebe.some((b) => b.taetigkeitsart === 'gewerbebetrieb'))
  const neueste = (feld: string, passt: (ab: string) => boolean) =>
    felder.filter((v) => v.feld === feld && passt(v.valid_from)).sort((a, b) => a.valid_from.localeCompare(b.valid_from) || a.recorded_at.localeCompare(b.recorded_at)).at(-1)?.wert
  /** The value recorded for the year itself (the Gewerbeertrag of an earlier year does not count). */
  const imJahr = (feld: string) => neueste(feld, (ab) => ab === `${jj}-01-01`) as string | number | undefined
  const amTag = (feld: string, tag: string) => neueste(feld, (ab) => ab <= tag) as boolean | undefined
  const jaNein = (v: boolean | undefined) => (v === undefined ? '' : v ? 'ja' : 'nein')
  const betrag = $state({ gewerbeertrag: '', wgb: '' })
  $effect(() => {
    void felder
    const g = imJahr('gewerbeertrag')
    const w = imJahr('wirtschaftlicher_geschaeftsbetrieb_receipts')
    betrag.gewerbeertrag = g === undefined ? '' : eingabe(typeof g === 'number' ? Math.round(g * 100) : cent(g))
    betrag.wgb = w === undefined ? '' : eingabe(typeof w === 'number' ? Math.round(w * 100) : cent(w))
  })
  // A return the Finanzamt asked for (§ 149 Abs. 1 Satz 2 AO): due whatever the limits say (#219).
  const ANGEFORDERT = $derived(
    (app.info?.mandantenart === 'natuerliche_person'
      ? [['umsatzsteuererklaerung', 'je.titel.ust'], ['einkommensteuer', 'einst.je.est'], ...(app.info.betriebe.some((b) => b.taetigkeitsart !== 'freiberuflich') ? [['gewerbesteuererklaerung', 'je.titel.gewst']] : [])]
      : app.info?.mandantenart === 'personengesellschaft'
        ? [['umsatzsteuererklaerung', 'je.titel.ust'], ['feststellungserklaerung', 'je.titel.feststellung'], ['gewerbesteuererklaerung', 'je.titel.gewst']]
        : [['umsatzsteuererklaerung', 'je.titel.ust'], ['koerperschaftsteuererklaerung', 'je.titel.kst'], ['gewerbesteuererklaerung', 'je.titel.gewst']]) as [string, Key][],
  )
  const angefordert = $derived(((neueste('requested_returns', (ab) => ab === `${jj}-01-01`) as string[] | undefined) ?? []))
  const anfordern = (art: string, an: boolean) => imJahrSetzen('requested_returns', an ? [...angefordert, art] : angefordert.filter((x) => x !== art))
  const imJahrSetzen = (feld: string, wert: unknown) => setzen({ valid_from: `${jj}-01-01`, [feld]: wert })
  function betragSpeichern(ev: SubmitEvent, feld: string, wert: string) {
    ev.preventDefault()
    imJahrSetzen(feld, typedNumber(wert))
  }
  async function taetigkeit(b: NonNullable<typeof app.info>['betriebe'][number], art: string) {
    busy = true
    error = null
    try {
      await command('betrieb.set_activity', { betrieb_id: b.id, start: b.taetigkeit_beginn ?? null, end: b.taetigkeit_ende ?? null, taetigkeitsart: art as 'gewerbebetrieb' | 'freiberuflich' })
      await infoLaden()
      toast(t('toast.gespeichert'))
    } catch (x) {
      error = x
    } finally {
      busy = false
    }
  }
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
        <div class="row-value">{t('einst.gewinn.fest', { rechtsform: app.info?.rechtsform ? t(`rf.${app.info.rechtsform}`) : '' })}<p class="quiet small" data-testid="gewinn-warum">{t(gewinnWarum(app.info?.rechtsform))}</p></div>
        <span></span>
      {:else}
        <div class="row-value">
          <label>
            <span class="sr">{t('einst.gewinn')}</span>
            <select value={e.gewinnermittlung ?? ''} disabled={busy} aria-describedby="gewinn-warum" onchange={(x) => gewinn(x.currentTarget.value as Gewinn)}>
              {#if !e.gewinnermittlung}<option value="">{t('einst.gewinn.offen')}</option>{/if}
              {#each ['einnahmenueberschuss', 'bilanz'] as const as g (g)}<option value={g}>{t(`wert.gewinn.${g}`)}</option>{/each}
            </select>
          </label>
          <p class="quiet small" id="gewinn-warum" data-testid="gewinn-warum">{t(gewinnWarum(app.info?.rechtsform))}</p>
        </div>
        {#if !e.gewinnermittlung && e.gewinnermittlung_vorschlag}
          <button type="button" class="link-btn" disabled={busy} onclick={() => gewinn(e!.gewinnermittlung_vorschlag!)}>{t('einst.gewinn.vorschlag', { wert: t(`wert.gewinn.${e.gewinnermittlung_vorschlag}`) })}</button>
        {:else}
          <span></span>
        {/if}
      {/if}
    </li>
    <li class="row">
      <span class="row-label"><span class="term" use:tip={t('einst.exempt.tip')}>{t('einst.exempt')}</span></span>
      <label class="row-value">
        <span class="sr">{t('einst.exempt')}</span>
        <select data-testid="exempt-turnover" value={exempt === null ? '' : String(exempt)} disabled={busy} onchange={(x) => setzen({ valid_from: `${heute().slice(0, 4)}-01-01`, exempt_turnover: x.currentTarget.value === 'true' })}>
          {#if exempt === null}<option value="">{t('einst.offen')}</option>{/if}
          <option value="true">{t('einst.exempt.ja')}</option><option value="false">{t('einst.exempt.nein')}</option>
        </select>
      </label>
      <span></span>
    </li>
    {#if e.gewinnermittlung_vorschlag === 'bilanz'}
      <li class="row">
        <span class="row-label"><span class="term" use:tip={t('einst.art25.tip')}>{t('einst.art25')}</span></span>
        <form id="art25-form" class="row-value" onsubmit={(ev) => (ev.preventDefault(), setzen({ valid_from: heute(), business_kind: art25.trim() }))}>
          <label><span class="sr">{t('einst.art25')}</span><input maxlength="25" data-testid="business-kind" bind:value={art25} required /></label>
        </form>
        <button form="art25-form" class="link-btn" aria-label={t('einst.art25.speichern')} disabled={busy || art25.trim() === artGespeichert}>{t('aktion.speichern')}</button>
      </li>
    {/if}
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
          {#each e.sondervorauszahlungen as v (v.year + v.recorded_at)}<span class="block">{t('einst.svz.v', { jahr: v.year, betrag: geld(v.amount), datum: datum(v.angemeldet_am), in: v.abzug_in })}</span>{:else}{t('einst.svz.keine')}{/each}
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
  {#if app.info && !(app.info.mandantenart === 'natuerliche_person' && !app.info.betriebe.length)}
    <h2 class="list-head" id="jahreserklaerungen">{t('einst.je')}</h2>
    <ul class="rows saetze" data-testid="einst-je">
      <li class="row">
        <span class="row-label">{t('einst.je.jahr')}</span>
        <label class="row-value"><span class="sr">{t('einst.je.jahr')}</span>
          <select bind:value={jj}>{#each [Number(heute().slice(0, 4)) - 1, Number(heute().slice(0, 4))] as j (j)}<option value={String(j)}>{j}</option>{/each}</select>
        </label>
        <span></span>
      </li>
      {#if mitBetrieb}
        {#each app.info?.betriebe ?? [] as b (b.id)}
          <li class="row">
            <span class="row-label"><span class="term" use:tip={t('einst.je.taetigkeit.tip')}>{t('einst.je.taetigkeit', { betrieb: b.name })}</span></span>
            <label class="row-value" class:missing={!b.taetigkeitsart}><span class="sr">{t('einst.je.taetigkeit', { betrieb: b.name })}</span>
              <select value={b.taetigkeitsart ?? ''} disabled={busy} onchange={(x) => taetigkeit(b, x.currentTarget.value)}>
                {#if !b.taetigkeitsart}<option value="" disabled>{t('ta.fehlt')}</option>{/if}
                <option value="gewerbebetrieb">{t('ta.gewerbebetrieb')}</option>
                <option value="freiberuflich">{t('ta.freiberuflich')}</option>
              </select>
            </label>
            <span></span>
          </li>
        {/each}
      {/if}
      {#if verein}
        {#each [['steuerbeguenstigt', `${jj}-12-31`], ['unternehmer', `${jj}-12-31`]] as [feld, tag] (feld)}
          <li class="row">
            <span class="row-label"><span class="term" use:tip={t(`einst.je.${feld}.tip` as Key)}>{t(`einst.je.${feld}` as Key)}</span></span>
            <label class="row-value"><span class="sr">{t(`einst.je.${feld}` as Key)}</span>
              <select value={jaNein(amTag(feld, tag))} disabled={busy} onchange={(x) => imJahrSetzen(feld, x.currentTarget.value === 'ja')}>
                {#if amTag(feld, tag) === undefined}<option value="" disabled>{t('einst.offen')}</option>{/if}
                <option value="ja">{t('einst.je.ja')}</option>
                <option value="nein">{t('einst.je.nein')}</option>
              </select>
            </label>
            <span></span>
          </li>
        {/each}
        {#if amTag('steuerbeguenstigt', `${jj}-12-31`) !== false}
          <li class="row">
            <span class="row-label"><span class="term" use:tip={t('einst.je.wgb.tip')}>{t('einst.je.wgb', { jahr: jj })}</span></span>
            <form id="wgb-form" class="row-value" onsubmit={(x) => betragSpeichern(x, 'wirtschaftlicher_geschaeftsbetrieb_receipts', betrag.wgb)}>
              <label><span class="sr">{t('einst.je.wgb', { jahr: jj })}</span><input class="betrag" inputmode="decimal" bind:value={betrag.wgb} placeholder={t('einst.offen')} required /></label>
            </form>
            <button form="wgb-form" class="link-btn" disabled={busy}>{t('aktion.speichern')}</button>
          </li>
        {/if}
      {/if}
      {#if verein || gewerblich}
        <li class="row">
          <span class="row-label"><span class="term" use:tip={t('einst.je.gewerbeertrag.tip')}>{t('einst.je.gewerbeertrag', { jahr: jj })}</span></span>
          <form id="gewerbeertrag-form" class="row-value" onsubmit={(x) => betragSpeichern(x, 'gewerbeertrag', betrag.gewerbeertrag)}>
            <label><span class="sr">{t('einst.je.gewerbeertrag', { jahr: jj })}</span><input class="betrag" inputmode="decimal" bind:value={betrag.gewerbeertrag} placeholder={t('einst.offen')} required /></label>
          </form>
          <button form="gewerbeertrag-form" class="link-btn" disabled={busy}>{t('aktion.speichern')}</button>
        </li>
      {/if}
      {#if gewerblich}
        <li class="row">
          <span class="row-label"><span class="term" use:tip={t('einst.je.fehlbetrag.tip')}>{t('einst.je.fehlbetrag', { jahr: Number(jj) - 1 })}</span></span>
          <label class="row-value"><span class="sr">{t('einst.je.fehlbetrag', { jahr: Number(jj) - 1 })}</span>
            <select value={jaNein(amTag('fehlbetrag_festgestellt', `${jj}-01-01`))} disabled={busy} onchange={(x) => imJahrSetzen('fehlbetrag_festgestellt', x.currentTarget.value === 'ja')}>
              {#if amTag('fehlbetrag_festgestellt', `${jj}-01-01`) === undefined}<option value="" disabled>{t('einst.offen')}</option>{/if}
              <option value="ja">{t('einst.je.ja')}</option>
              <option value="nein">{t('einst.je.nein')}</option>
            </select>
          </label>
          <span></span>
        </li>
      {/if}
      <li class="row">
        <span class="row-label"><span class="term" use:tip={t('einst.je.angefordert.tip')}>{t('einst.je.angefordert', { jahr: jj })}</span></span>
        <span class="row-value angefordert" data-testid="angefordert">
          {#each ANGEFORDERT as [art, key] (art)}
            <label class="check"><input type="checkbox" checked={angefordert.includes(art)} disabled={busy} onchange={(x) => anfordern(art, x.currentTarget.checked)} /><span>{t(key, { jahr: jj })}</span></label>
          {/each}
        </span>
        <span></span>
      </li>
    </ul>
  {/if}
  {#if e.unter_altem_wert.length}
    <section class="note attn alt">
      <p><strong><span class="term" use:tip={t('einst.alt.tip')}>{t('einst.alt')}</span></strong></p>
      <ul class="plain">
        {#each e.unter_altem_wert as a (a.meldung + a.version + a.feld)}
          <li><a href={`#/steuern/${a.meldung}`}>{t('einst.alt.v', { meldung: a.meldung, version: a.version, feld: a.feld, damals: String(a.damals), heute: String(a.today) })}</a></li>
        {/each}
      </ul>
    </section>
  {/if}
{/if}

<style>
  .angefordert {
    display: flex;
    flex-direction: column;
    gap: var(--s1);
  }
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
  .betrag {
    width: 16ch;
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
