<script lang="ts">
  // ELStAM by hand (elstam.record, elstam.list): the person reads the Merkmale in the official
  // portal and records them with the day and the source; every retrieval stays in the history.
  import { command, query, type Schemas, type QueryResult } from '../../lib/api'
  import { t, datum } from '../../lib/i18n.svelte'
  import { toast } from '../../lib/toast.svelte'
  import { tip } from '../../lib/tip'
  import { heute } from '../../lib/mandant'
  import Refusal from '../../lib/Refusal.svelte'
  import Warnungen from '../../lib/Warnungen.svelte'
  import { shownNumber, typedNumber as zahl } from '../../lib/buch'

  let { id, lohnsteuer, geaendert }: { id: string; lohnsteuer: Schemas['LohnsteuerMerkmale']; geaendert: () => void } = $props()
  let verlauf = $state<QueryResult<'elstam.list'>['retrievals']>([])
  let fehler = $state<unknown>(null)
  let warnungen = $state<{ code: string; text: string }[]>([])
  let busy = $state(false)
  const f = $state({ am: heute(), quelle: '', ab: '', klasse: '1', zkf: '0', konf: '', basis: '0', fbJahr: '0', fbMonat: '0', kappung: false })
  $effect(() => {
    f.klasse = String(lohnsteuer.steuerklasse)
    f.zkf = shownNumber(lohnsteuer.kinderfreibetraege ?? '0')
    f.konf = lohnsteuer.konfession ?? ''
    f.kappung = lohnsteuer.kirchensteuer_kappung ?? false
    f.basis = shownNumber(lohnsteuer.private_basisbeitraege_monat ?? '0')
    f.fbJahr = shownNumber(lohnsteuer.freibetrag_jahr ?? '0')
    f.fbMonat = shownNumber(lohnsteuer.freibetrag_monat ?? '0')
  })
  async function laden() {
    verlauf = (await query('elstam.list', { employee_id: id })).retrievals
  }
  $effect(() => {
    void id
    laden().catch((e) => (fehler = e))
  })
  async function eintragen(e: SubmitEvent) {
    e.preventDefault()
    fehler = null
    busy = true
    try {
      const r = await command('elstam.record', {
        employee_id: id,
        retrieved_on: f.am,
        source: f.quelle.trim() || t('lohn.el.quelle.vorgabe'),
        valid_from: f.ab || null,
        lohnsteuer: { ...lohnsteuer, steuerklasse: +f.klasse, kinderfreibetraege: zahl(f.zkf), konfession: (f.konf || null) as Schemas['Konfession'] | null, kirchensteuer_kappung: !!f.konf && f.kappung, private_basisbeitraege_monat: zahl(f.basis), freibetrag_jahr: zahl(f.fbJahr), freibetrag_monat: zahl(f.fbMonat) },
      })
      warnungen = r.warnings ?? []
      toast(t(r.changed ? 'lohn.el.neu' : 'lohn.el.gleich'))
      await laden()
      if (r.changed) geaendert()
    } catch (x) {
      fehler = x
    } finally {
      busy = false
    }
  }
</script>

<details class="elstam" data-testid="elstam">
  <summary>{t('lohn.el.titel')}</summary>
  <p class="small quiet">{t('lohn.el.zeile')}</p>
  <form onsubmit={eintragen}>
    <label class="field"><span>{t('lohn.el.am')}</span><input type="date" bind:value={f.am} required /></label>
    <label class="field"><span>{t('lohn.el.quelle')}</span><input bind:value={f.quelle} placeholder={t('lohn.el.quelle.vorgabe')} autocomplete="off" /></label>
    <label class="field"><span>{t('lohn.p.klasse')}</span><select bind:value={f.klasse}>{#each ['1', '2', '3', '4', '5', '6'] as k (k)}<option value={k}>{k}</option>{/each}</select></label>
    <label class="field"><span>{t('lohn.p.zkf')}</span><input bind:value={f.zkf} inputmode="decimal" autocomplete="off" /></label>
    <label class="field"><span>{t('lohn.p.konfession')}</span><select bind:value={f.konf}><option value="">{t('lohn.konf.keine')}</option><option value="ev">{t('lohn.konf.ev')}</option><option value="rk">{t('lohn.konf.rk')}</option></select></label>
    {#if f.konf}<label class="check"><input type="checkbox" bind:checked={f.kappung} /> <span use:tip={t('lohn.p.kappung.tip')}>{t('lohn.p.kappung')}</span></label>{/if}
    <label class="field"><span>{t('lohn.p.basis')}</span><input bind:value={f.basis} inputmode="decimal" autocomplete="off" /></label>
    <label class="field"><span>{t('lohn.el.fb.jahr')}</span><input bind:value={f.fbJahr} inputmode="decimal" autocomplete="off" data-testid="fb-jahr" /></label>
    <label class="field"><span>{t('lohn.el.fb.monat')}</span><input bind:value={f.fbMonat} inputmode="decimal" autocomplete="off" /></label>
    <label class="field"><span>{t('lohn.el.ab')}</span><input type="date" bind:value={f.ab} /></label>
    <Refusal error={fehler} />
    <Warnungen {warnungen} />
    <p><button class="btn" disabled={busy}>{t('lohn.el.speichern')}</button></p>
  </form>
  {#if verlauf.length}
    <h4 class="label">{t('lohn.el.verlauf')}</h4>
    <ul class="plain small" data-testid="elstam-verlauf">
      {#each verlauf as v (v.retrieval_id)}
        <li>{t('lohn.el.verlauf.zeile', { datum: datum(v.retrieved_on), quelle: v.source, neu: v.changed ? t('lohn.el.verlauf.neu', { datum: datum(v.valid_from) }) : '' })}</li>
      {/each}
    </ul>
  {/if}
</details>

<style>
  .elstam form {
    display: grid;
    gap: var(--s2);
    max-width: 480px;
    margin: var(--s2) 0;
  }
</style>
