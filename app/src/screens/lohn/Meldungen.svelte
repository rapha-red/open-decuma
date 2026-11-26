<script lang="ts">
  // Meldungen of Lohn: the Lohnsteuer-Anmeldungen, one per Anmeldungszeitraum with a settled run,
  // and the set-up of payroll with the one lohnsteuerliche Betriebsstätte ("Finanzamt und
  // Steuernummer für die Lohnsteuer", preset with the Mandant's, overwritable). There is exactly
  // one Betriebsstätte; a second cannot be entered.
  import { command, query, type Schemas, type QueryResult } from '../../lib/api'
  import { t, datum } from '../../lib/i18n.svelte'
  import type { Key } from '../../lib/strings'
  import { geld } from '../../lib/buch'
  import { toast } from '../../lib/toast.svelte'
  import { heute } from '../../lib/mandant'
  import { zeitraumName } from '../../lib/lohn'
  import Refusal from '../../lib/Refusal.svelte'
  import SvBlatt from './SvBlatt.svelte'
  import Checkliste from './Checkliste.svelte'
  import { JAHRESMELDUNGEN } from '../../lib/lohn'

  let { id }: { id?: string } = $props()

  const LAENDER: Schemas['Land'][] = ['BW', 'BY', 'BE', 'BB', 'HB', 'HH', 'HE', 'MV', 'NI', 'NW', 'RP', 'SL', 'SN', 'ST', 'SH', 'TH']
  let zeilen = $state<Schemas['LstaListe']['zeilen']>([])
  let stand = $state<Schemas['LohnEinstellungen'] | null>(null)
  let error = $state<unknown>(null)
  let fehler = $state<unknown>(null)
  const f = $state({ gueltig_ab: heute(), land: '', u1: false, zeitraum: '', finanzamt: '', steuernummer: '', iban: '', bnr: '', minijob: false, sofort: '', uv: '', hjav: '', schaetzung: '' })
  // The reports for the SV-Meldeportal of this year, the yearly ones under Jahresende.
  const jahr = +heute().slice(0, 4)
  let sv = $state<Schemas['SvMeldung'][]>([])
  const blatt = $derived(id?.startsWith('sv-') ? sv.find((m) => m.schluessel === id.slice(3)) : undefined)
  async function svLaden() {
    sv = (await query('sv_meldung.liste', { jahr })).meldungen.filter((m) => !JAHRESMELDUNGEN.includes(m.art))
  }
  // The proposal of the Anmeldungszeitraum (§ 41a Abs. 2 EStG): the person confirms it by saving.
  const v = $state({ jahr: String(jahr), art: 'vorjahr', lohnsteuer: '', monate: '12' })
  let vorschlag = $state<QueryResult<'lohnsteuer_anmeldung.zeitraum_vorschlag'> | null>(null)
  let vFehler = $state<unknown>(null)
  const zahl = (x: string) => x.trim().replace(/\./g, '').replace(',', '.')
  async function vorschlagen(e: SubmitEvent) {
    e.preventDefault()
    vFehler = null
    vorschlag = null
    try {
      vorschlag = await query('lohnsteuer_anmeldung.zeitraum_vorschlag', {
        jahr: +v.jahr,
        grundlage: v.art === 'vorjahr' ? { vorjahr: { lohnsteuer: zahl(v.lohnsteuer), monate: +v.monate } } : { neu: { lohnsteuer_erster_voller_monat: v.lohnsteuer.trim() ? zahl(v.lohnsteuer) : null } },
      })
    } catch (x) {
      vFehler = x
    }
  }
  async function laden() {
    try {
      stand = await query('lohn.einstellungen', {})
      const e = stand.staende.at(-1)?.einstellungen
      Object.assign(f, {
        land: e?.land ?? '',
        u1: e?.u1_pflichtig ?? false,
        zeitraum: e?.anmeldungszeitraum ?? '',
        finanzamt: e?.lohnsteuer_finanzamt ?? stand.mandant_finanzamt ?? '',
        steuernummer: e?.lohnsteuer_steuernummer ?? stand.mandant_steuernummer ?? '',
        iban: e?.finanzamt_iban ?? '',
        bnr: e?.betriebsnummer ?? '',
        minijob: e?.minijob_lastschriftmandat ?? false,
        sofort: e?.sofortmeldung_branch == null ? '' : e.sofortmeldung_branch ? 'ja' : 'nein',
        uv: e?.uv_unternehmensnummer ?? '',
        hjav: e?.uv_hoechstjahresarbeitsverdienst ?? '',
        schaetzung: e?.contribution_estimate ?? '',
      })
      zeilen = (await query('lohnsteuer_anmeldung.liste', {})).zeilen
      await svLaden()
    } catch (e) {
      error = e
    }
  }
  laden()
  const aktuell = $derived(stand?.staende.at(-1))
  async function speichern(e: SubmitEvent) {
    e.preventDefault()
    fehler = null
    try {
      await command('lohn.einstellungen_setzen', {
        gueltig_ab: f.gueltig_ab,
        einstellungen: {
          land: f.land,
          u1_pflichtig: f.u1,
          anmeldungszeitraum: (f.zeitraum || null) as Schemas['Anmeldungszeitraum'] | null,
          lohnsteuer_finanzamt: f.finanzamt.trim() || null,
          lohnsteuer_steuernummer: f.steuernummer.trim() || null,
          finanzamt_iban: f.iban.trim() || null,
          betriebsnummer: f.bnr.trim() || null,
          minijob_lastschriftmandat: f.minijob,
          sofortmeldung_branch: f.sofort ? f.sofort === 'ja' : null,
          uv_unternehmensnummer: f.uv.trim() || null,
          uv_hoechstjahresarbeitsverdienst: f.hjav.trim().replace(/\./g, '').replace(',', '.') || null,
          contribution_estimate: (f.schaetzung || null) as Schemas['ContributionEstimateProcedure'] | null,
        },
      })
      toast(t('lohn.e.gespeichert'))
      await laden()
    } catch (x) {
      fehler = x
    }
  }
  const zustand = (z: string) => (z === 'uebermittelt' ? 'an' : z === 'freigegeben' ? '' : 'attn')
</script>

<Refusal {error} />
<section>
  <h2 class="list-head">{t('lohn.m.lsta')}</h2>
  {#if zeilen.length}
    <div class="table">
      <table aria-label={t('lohn.m.lsta')}>
        <thead>
          <tr><th scope="col">{t('lohn.m.zeitraum')}</th><th scope="col">{t('lohn.m.stand')}</th><th scope="col">{t('lohn.m.frist')}</th><th scope="col" class="num">{t('lohn.m.betrag')}</th></tr>
        </thead>
        <tbody>
          {#each zeilen as z (z.zeitraum)}
            <tr>
              <td class="first"><a href={'#/lohn/meldungen/lsta-' + z.zeitraum}>{t('lohn.lsta.titel', { zeitraum: zeitraumName(z.zeitraum) })}</a></td>
              <td><span class="status {zustand(z.zustand)}">{t(`lohn.zustand.${z.zustand}` as Key)}</span> <span class="small quiet">{z.naechster_schritt.text}</span></td>
              <td>{z.frist ? datum(z.frist) : ''}</td>
              <td class="num amount">{z.betrag !== null && z.betrag !== undefined ? geld(z.betrag) : ''}</td>
            </tr>
          {/each}
        </tbody>
      </table>
    </div>
  {:else}
    <p class="lead">{t('lohn.m.leer')}</p>
  {/if}
</section>

<section class="block">
  <h2 class="list-head">{t('lohn.sv.titel')}</h2>
  <ul class="wer">
    <li>{t('lohn.sv.wer.decuma')} <span class="status an">{t('lohn.wer.decuma')}</span></li>
    <li>{t('lohn.sv.wer.hand')} <span class="status">{t('lohn.wer.hand')}</span></li>
  </ul>
  <p class="small quiet">{t('lohn.sv.warum')}</p>
  {#if sv.length}
    <ul class="rows sv">
      {#each sv as m (m.schluessel)}
        <li data-testid="sv-meldung">
          <a href={'#/lohn/meldungen/sv-' + m.schluessel}>{m.titel}</a>
          <span class="small quiet">{m.formular}</span>
          <span class="status {m.vermerk ? 'an' : 'attn'}">{m.vermerk ? t('lohn.sv.am', { datum: datum(m.vermerk.am) }) : m.frist ? t('lohn.sv.frist', { datum: datum(m.frist) }) : ''}</span>
        </li>
      {/each}
    </ul>
  {:else}
    <p class="small quiet">{t('lohn.sv.leer')}</p>
  {/if}
  <p class="small"><a href="#/lohn/jahr">{t('lohn.sv.jahr')}</a></p>
</section>

<Checkliste geaendert={laden} />

<section class="block">
  <h2 class="list-head">{t('lohn.v.titel')}</h2>
  <p class="small quiet">{t('lohn.v.zeile')}</p>
  <form class="einrichtung" onsubmit={vorschlagen}>
    <label class="field"><span>{t('lohn.v.jahr')}</span><input type="number" bind:value={v.jahr} min="2026" required /></label>
    <label class="field"><span>{t('lohn.v.art')}</span><select bind:value={v.art}><option value="vorjahr">{t('lohn.v.vorjahr')}</option><option value="neu">{t('lohn.v.neu')}</option></select></label>
    <label class="field"><span>{t(v.art === 'vorjahr' ? 'lohn.v.lst_vorjahr' : 'lohn.v.lst_monat')}</span><input bind:value={v.lohnsteuer} inputmode="decimal" autocomplete="off" required={v.art === 'vorjahr'} /></label>
    {#if v.art === 'vorjahr'}<label class="field"><span>{t('lohn.v.monate')}</span><input type="number" bind:value={v.monate} min="1" max="12" required /></label>{/if}
    <p><button class="btn">{t('lohn.v.rechnen')}</button></p>
  </form>
  <Refusal error={vFehler} />
  {#if vorschlag}
    <p class="note" data-testid="vorschlag">{t('lohn.v.ergebnis', { betrag: geld(vorschlag.massgebende_lohnsteuer), zeitraum: t(`lohn.e.zeitraum.${vorschlag.vorschlag}` as Key) })}
      <button type="button" class="link-btn" onclick={() => (f.zeitraum = vorschlag!.vorschlag)}>{t('lohn.v.uebernehmen')}</button></p>
  {/if}
</section>

<section class="block">
  <h2 class="list-head">{t('lohn.e.titel')}</h2>
  {#if aktuell}<p class="small quiet">{t('lohn.e.stand', { datum: datum(aktuell.gueltig_ab) })}</p>{/if}
  <form class="einrichtung" onsubmit={speichern}>
    <label class="field"><span>{t('lohn.e.land')}</span><select bind:value={f.land} required><option value="" disabled>{t('lohn.e.land.waehlen')}</option>{#each LAENDER as l (l)}<option value={l}>{t(`land.${l}` as Key)}</option>{/each}</select></label>
    <label class="field"><span>{t('lohn.e.zeitraum')}</span><select bind:value={f.zeitraum}><option value="">{t('lohn.e.zeitraum.offen')}</option>{#each ['monat', 'vierteljahr', 'jahr'] as const as z (z)}<option value={z}>{t(`lohn.e.zeitraum.${z}`)}</option>{/each}</select></label>
    <label class="check"><input type="checkbox" bind:checked={f.u1} /> <span>{t('lohn.e.u1')}</span></label>
    <label class="field"><span>{t('lohn.e.bnr')}</span><input class="mono" bind:value={f.bnr} inputmode="numeric" maxlength="8" autocomplete="off" /></label>
    <label class="check"><input type="checkbox" bind:checked={f.minijob} /> <span>{t('lohn.e.minijob_lastschrift')}</span></label>
    <label class="field"><span>{t('lohn.e.uv')}</span><input class="mono" bind:value={f.uv} autocomplete="off" data-testid="uv-nr" /></label>
    <p class="small quiet">{t('lohn.e.uv.zeile')}</p>
    <label class="field"><span>{t('lohn.e.hjav')}</span><input bind:value={f.hjav} inputmode="decimal" autocomplete="off" data-testid="uv-hjav" /></label>
    <label class="field"><span>{t('lohn.e.sofort')}</span><select bind:value={f.sofort} data-testid="sofort"><option value="">{t('lohn.e.sofort.offen')}</option><option value="ja">{t('lohn.e.sofort.ja')}</option><option value="nein">{t('lohn.e.sofort.nein')}</option></select></label>
    <p class="small quiet">{t('lohn.e.sofort.zeile')}</p>
    <label class="field"><span>{t('lohn.e.schaetzung')}</span><select bind:value={f.schaetzung} data-testid="schaetzung"><option value="">{t('lohn.e.schaetzung.keine')}</option>{#each ['expected_amount', 'previous_month'] as const as v (v)}<option value={v}>{t(`lohn.e.schaetzung.${v}`)}</option>{/each}</select></label>
    <p class="small quiet">{t('lohn.e.schaetzung.zeile')}</p>
    <fieldset class="bst">
      <legend class="label">{t('lb.titel')}</legend>
      <p class="small">{t('lohn.e.eine')}</p>
      <label class="field"><span>{t('lb.finanzamt')}</span><input bind:value={f.finanzamt} autocomplete="off" /></label>
      <label class="field"><span>{t('lb.stnr')}</span><input class="mono" bind:value={f.steuernummer} autocomplete="off" /></label>
      <label class="field"><span>{t('lohn.e.iban')}</span><input class="mono" bind:value={f.iban} autocomplete="off" /></label>
      <p class="small quiet">{t('lb.line', { finanzamt: stand?.mandant_finanzamt || t('lohn.e.mandant_ohne') })}</p>
      <p class="small quiet">{t('lb.mehrere')}</p>
    </fieldset>
    <label class="field"><span>{t('lohn.gueltig_ab')}</span><input type="date" bind:value={f.gueltig_ab} required /></label>
    <Refusal error={fehler} />
    <p><button class="btn primary">{t('lohn.e.speichern')}</button></p>
  </form>
</section>

{#if blatt}<SvBlatt m={blatt} {jahr} close="/lohn/meldungen" trail={[[t('nav.lohn'), '#/lohn/meldungen']]} geaendert={svLaden} />{/if}

<style>
  .rows {
    list-style: none;
    padding: 0;
  }
  .rows li {
    display: grid;
    grid-template-columns: minmax(0, 1fr) minmax(0, 1fr) auto;
    gap: var(--s2) var(--s3);
    padding: var(--s2) 0;
    border-bottom: var(--hairline);
  }
  .wer {
    display: grid;
    gap: var(--s1);
    font-size: var(--fs-sm);
    padding: 0;
    list-style: none;
  }
  @media (max-width: 760px) {
    .rows li {
      grid-template-columns: minmax(0, 1fr);
    }
  }
  .block {
    margin-top: var(--s6);
  }
  .einrichtung {
    display: grid;
    /* a fieldset is as wide as its content otherwise: the page scrolled sideways at 390 px */
    grid-template-columns: minmax(0, 1fr);
    gap: var(--s3);
    max-width: 560px;
    margin-top: var(--s3);
  }
  .bst {
    min-width: 0;
    border: var(--hairline);
    border-radius: var(--r);
    padding: var(--s3) var(--s4);
    margin: 0;
    display: grid;
    gap: var(--s2);
  }
  .bst .label {
    font-weight: var(--fw-semibold);
    padding: 0 var(--s1);
  }
</style>
