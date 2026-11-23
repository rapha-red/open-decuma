<script lang="ts">
  // Steuern > Einstellungen as sentences: Umsatzsteuer, Besteuerungsart, Finanzamt and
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
  /** The first day the Mandant files a Voranmeldung: a Land entered for the first time applies from then. */
  let erstesVaz = $state<string | null>(null)
  let error = $state<unknown>(null)
  async function laden() {
    try {
      const [x, st, verlauf] = await Promise.all([lesen<Einstellungen>('steuern.einstellungen', {}), query('stammdaten.gueltig', { datum: heute() }), query('stammdaten.verlauf', {}).catch(() => null)])
      ;[e, stand] = [x, st]
      // the year the valid Dauerfristverlängerung started, from the history of the master data
      const alle = (verlauf ?? []) as { feld: string; wert: unknown; gueltig_ab: string }[]
      erstesVaz = alle.filter((v) => v.feld === 'voranmeldungszeitraum').map((v) => v.gueltig_ab).sort()[0] ?? null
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

  let dfvAuf = $state(false)
  let dfv = $state<'ja' | 'nein'>('nein')
  let dfvJahr = $state(String(new Date().getFullYear()))
  async function dfvSpeichern(ev: SubmitEvent) {
    ev.preventDefault()
    if (await setzen({ gueltig_ab: `${dfvJahr}-01-01`, dauerfristverlaengerung: dfv === 'ja' })) dfvAuf = false
  }

  let svzAuf = $state(false)
  let svz = $state({ jahr: String(new Date().getFullYear()), betrag: '', angemeldet_am: heute() })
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
      <span class="row-label"><span class="term" use:tip={t('einst.dfv.tip')}>{t('einst.dfv')}</span></span>
      <span class="row-value" data-testid="dfv">{stand?.dauerfristverlaengerung ? t('einst.dfv.ja', { jahr: dfvSeit ?? '' }) : t('einst.dfv.nein')}</span>
      <button type="button" class="link-btn" aria-expanded={dfvAuf} onclick={() => ((dfv = stand?.dauerfristverlaengerung ? 'ja' : 'nein'), (dfvAuf = !dfvAuf))}>{t('aktion.aendern')}</button>
    </li>
    {#if dfvAuf}
      <li>
        <form class="inline-form" onsubmit={dfvSpeichern}>
          <fieldset>
            <legend>{t('einst.dfv.frage')}</legend>
            <label class="check"><input type="radio" name="dfv" value="ja" bind:group={dfv} /> {t('organ.ja')}</label>
            <label class="check"><input type="radio" name="dfv" value="nein" bind:group={dfv} /> {t('organ.nein')}</label>
          </fieldset>
          <label class="field"><span>{t('einst.dfv.ab')}</span><input type="number" min="2026" max="2100" bind:value={dfvJahr} required /></label>
          <button class="btn primary" disabled={busy}>{t('aktion.speichern')}</button>
        </form>
      </li>
    {/if}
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
      <span class="row-label"><span class="term" use:tip={t('einst.weg.tip')}>{t('einst.weg')}</span></span>
      <span class="row-value">{t('einst.weg.v')}</span>
      <span></span>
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
  .inline-form {
    display: flex;
    flex-wrap: wrap;
    gap: var(--s3) var(--s4);
    align-items: flex-end;
    padding: var(--s3) 0 var(--s4);
    border-bottom: var(--hairline);
  }
  .inline-form fieldset {
    display: flex;
    gap: var(--s4);
    border: 0;
    margin: 0;
    padding: 0;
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
