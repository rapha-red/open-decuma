<script lang="ts">
  // Meldungen of Lohn: the Lohnsteuer-Anmeldungen, one per Anmeldungszeitraum with a settled run,
  // and the set-up of payroll with the one lohnsteuerliche Betriebsstätte ("Finanzamt und
  // Steuernummer für die Lohnsteuer", preset with the Mandant's, overwritable). There is exactly
  // one Betriebsstätte; a second cannot be entered.
  import { command, query, type Schemas } from '../../lib/api'
  import { t, datum } from '../../lib/i18n.svelte'
  import type { Key } from '../../lib/strings'
  import { geld } from '../../lib/buch'
  import { toast } from '../../lib/toast.svelte'
  import { heute } from '../../lib/mandant'
  import { zeitraumName } from '../../lib/lohn'
  import Refusal from '../../lib/Refusal.svelte'

  const LAENDER: Schemas['Land'][] = ['BW', 'BY', 'BE', 'BB', 'HB', 'HH', 'HE', 'MV', 'NI', 'NW', 'RP', 'SL', 'SN', 'ST', 'SH', 'TH']
  let zeilen = $state<Schemas['LstaListe']['zeilen']>([])
  let stand = $state<Schemas['LohnEinstellungen'] | null>(null)
  let error = $state<unknown>(null)
  let fehler = $state<unknown>(null)
  const f = $state({ gueltig_ab: heute(), land: '', u1: false, zeitraum: '', finanzamt: '', steuernummer: '' })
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
      })
      zeilen = (await query('lohnsteuer_anmeldung.liste', {})).zeilen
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
  <h2 class="list-head">{t('lohn.e.titel')}</h2>
  {#if aktuell}<p class="small quiet">{t('lohn.e.stand', { datum: datum(aktuell.gueltig_ab) })}</p>{/if}
  <form class="einrichtung" onsubmit={speichern}>
    <label class="field"><span>{t('lohn.e.land')}</span><select bind:value={f.land} required><option value="" disabled>{t('lohn.e.land.waehlen')}</option>{#each LAENDER as l (l)}<option value={l}>{t(`land.${l}` as Key)}</option>{/each}</select></label>
    <label class="field"><span>{t('lohn.e.zeitraum')}</span><select bind:value={f.zeitraum}><option value="">{t('lohn.e.zeitraum.offen')}</option>{#each ['monat', 'vierteljahr', 'jahr'] as const as z (z)}<option value={z}>{t(`lohn.e.zeitraum.${z}`)}</option>{/each}</select></label>
    <label class="check"><input type="checkbox" bind:checked={f.u1} /> <span>{t('lohn.e.u1')}</span></label>
    <fieldset class="bst">
      <legend class="label">{t('lb.titel')}</legend>
      <p class="small">{t('lohn.e.eine')}</p>
      <label class="field"><span>{t('lb.finanzamt')}</span><input bind:value={f.finanzamt} autocomplete="off" /></label>
      <label class="field"><span>{t('lb.stnr')}</span><input class="mono" bind:value={f.steuernummer} autocomplete="off" /></label>
      <p class="small quiet">{t('lb.line', { finanzamt: stand?.mandant_finanzamt || t('lohn.e.mandant_ohne') })}</p>
      <p class="small quiet">{t('lb.mehrere')}</p>
    </fieldset>
    <label class="field"><span>{t('lohn.gueltig_ab')}</span><input type="date" bind:value={f.gueltig_ab} required /></label>
    <Refusal error={fehler} />
    <p><button class="btn primary">{t('lohn.e.speichern')}</button></p>
  </form>
</section>

<style>
  .block {
    margin-top: var(--s6);
  }
  .einrichtung {
    display: grid;
    gap: var(--s3);
    max-width: 560px;
    margin-top: var(--s3);
  }
  .bst {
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
