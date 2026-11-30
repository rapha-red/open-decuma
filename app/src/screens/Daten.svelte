<script lang="ts" module>
  // Mandanten exported today in this browser, so the deletion dialog can say the export is ready.
  const exportiert = new Map<string, string>()
</script>

<script lang="ts">
  // Daten: the export of the Mandant at any time, then deleting the Mandant or the Account.
  import { command, datei, type Warnung } from '../lib/api'
  import { speichern } from '../lib/liste'
  import { app, laden, inhaber } from '../lib/app.svelte'
  import { t, datum } from '../lib/i18n.svelte'
  import { heute, type MandantInfo } from '../lib/mandant'
  import { go } from '../lib/router.svelte'
  import { toast } from '../lib/toast.svelte'
  import Sheet from '../lib/Sheet.svelte'
  import Confirm from '../lib/Confirm.svelte'
  import Refusal from '../lib/Refusal.svelte'
  import Warnungen from '../lib/Warnungen.svelte'

  let { info }: { info: MandantInfo } = $props()
  const zurueck = '#/konto/unternehmen'
  let link = $state<{ download_url: string; valid_until: string; payroll_included: boolean; warnings?: Warnung[] } | null>(null)
  let error = $state<unknown>(null)
  let busy = $state(false)
  let mandantFrage = $state(false)
  // Set when this Mandant was exported today in this browser.
  let heuteExportiert = $state(false)
  const bereit = $derived(heuteExportiert || exportiert.get(info.mandant_id) === heute())

  async function exportieren() {
    busy = true
    error = null
    try {
      link = await command('mandant.export', {})
      // An export without payroll is not the complete one a deletion asks for.
      if (link!.payroll_included) {
        exportiert.set(info.mandant_id, heute())
        heuteExportiert = true
      }
      toast(t('daten.export.bereit'))
    } catch (e) {
      error = e
    } finally {
      busy = false
    }
  }

  async function herunterladen() {
    busy = true
    error = null
    try {
      speichern(await datei(link!.download_url), `decuma-export${link!.payroll_included ? '' : '-ohne-lohn'}-${heute()}.zip`)
      toast(t('daten.heruntergeladen'))
    } catch (e) {
      error = e
    } finally {
      busy = false
    }
  }

  // The exports for the Berater and the tax audit, each a Command (datev.export,
  // verfahrensdokumentation.export, check.export); the files arrive in the result.
  const jahr = heute().slice(0, 4)
  const zr = $state({ von: `${jahr}-01-01`, bis: heute(), berater: '', mandant: '', eroeffnung: false })
  let warnungen = $state<Warnung[]>([])
  async function laden_(name: 'datev.export' | 'verfahrensdokumentation.export' | 'check.export') {
    busy = true
    error = null
    try {
      if (name === 'datev.export' && zr.berater && zr.mandant)
        await command('betrieb.set_datev', { beraternummer: Number(zr.berater), mandantennummer: Number(zr.mandant) })
      const p = name === 'verfahrensdokumentation.export' ? {} : name === 'datev.export' ? { von: zr.von, bis: zr.bis, eroeffnung: zr.eroeffnung } : { von: zr.von, bis: zr.bis }
      const r = (await command(name, p as never)) as { files: { file_name: string; media_type: string; content: string }[]; warnings?: Warnung[] }
      warnungen = r.warnings ?? []
      for (const d of r.files) speichern(new Blob([Uint8Array.from(atob(d.content), (c) => c.charCodeAt(0))], { type: d.media_type }), d.file_name)
      toast(t('daten.erzeugt', { n: r.files.length }))
    } catch (e) {
      error = e
    } finally {
      busy = false
    }
  }

  async function mandantLoeschen(passwort: string) {
    const r: { warnings?: Warnung[] } = await command('mandant.delete', { password: passwort })
    await laden()
    // The warnings of the Command (kein_export) come with the confirmation, as they arrived.
    toast([t('daten.mandant.geloescht', { name: info.display_name }), ...(r.warnings ?? []).map((w) => w.text)].join(' '))
    go(app.mandanten.length ? '/konto/unternehmen' : '/start')
  }

</script>

<Sheet title={t('daten.titel')} close={zurueck} trail={[[t('konto.titel'), zurueck]]}>
  <section aria-labelledby="export-h">
    <h3 id="export-h">{t('daten.export.titel')}</h3>
    <p class="quiet">{t('daten.export.text')}</p>
    {#if link}
      <Warnungen warnungen={link.warnings ?? []} />
      <p><button type="button" class="btn primary" disabled={busy} onclick={herunterladen}>{t('daten.export.herunterladen')}</button></p>
      <p class="quiet">{t('daten.export.gueltig', { zeit: datum(link.valid_until, true) })}</p>
    {:else}
      <button type="button" class="btn primary" disabled={busy} onclick={exportieren}>{t('daten.export.aktion')}</button>
    {/if}
    <Refusal {error} />
  </section>
  <section aria-labelledby="umstieg-h">
    <h3 id="umstieg-h">{t('daten.umstieg')}</h3>
    <p class="quiet">{t('um.row')}</p>
    <p><a class="btn" href="#/konto/unternehmen/umstieg/quelle">{t('um.start')}</a></p>
  </section>
  <section aria-labelledby="pruefung-h">
    <h3 id="pruefung-h">{t('daten.pruefung.titel')}</h3>
    <div class="zeitraum">
      <label class="field"><span>{t('daten.von')}</span><input type="date" bind:value={zr.von} /></label>
      <label class="field"><span>{t('daten.bis')}</span><input type="date" bind:value={zr.bis} /></label>
    </div>
    <h4>{t('daten.datev')}</h4>
    <p class="quiet">{t('daten.datev.text')}</p>
    <div class="zeitraum">
      <label class="field"><span>{t('daten.datev.berater')}</span><input class="input" inputmode="numeric" bind:value={zr.berater} /></label>
      <label class="field"><span>{t('daten.datev.mandant')}</span><input class="input" inputmode="numeric" bind:value={zr.mandant} /></label>
    </div>
    <label class="check" title={t('daten.eroeffnung.tip')}><input type="checkbox" bind:checked={zr.eroeffnung} /> <span>{t('daten.eroeffnung')}</span></label>
    <p><button type="button" class="btn" disabled={busy} onclick={() => laden_('datev.export')}>{t('daten.datev.aktion')}</button></p>
    <h4>{t('daten.pr')}</h4>
    <p class="quiet">{t('daten.pr.text')}</p>
    <p><button type="button" class="btn" disabled={busy} onclick={() => laden_('check.export')}>{t('daten.pr.aktion')}</button></p>
    <h4>{t('daten.vd')}</h4>
    <p class="quiet">{t('daten.vd.text')}</p>
    <p><button type="button" class="btn" disabled={busy} onclick={() => laden_('verfahrensdokumentation.export')}>{t('daten.vd.aktion')}</button></p>
    <Warnungen {warnungen} />
  </section>
  {#if inhaber()}
  <section class="danger" aria-labelledby="loeschen-h">
    <h3 id="loeschen-h">{t('daten.loeschen.titel')}</h3>
    <p><button type="button" class="btn" onclick={() => (mandantFrage = true)}>{t('daten.mandant.aktion')}</button></p>
    <p><a class="btn" href="#/konto/du/loeschen">{t('daten.account.aktion')}</a></p>
  </section>
  {/if}
</Sheet>

<style>
  .zeitraum {
    display: flex;
    flex-wrap: wrap;
    gap: 12px;
  }
</style>

<Confirm bind:open={mandantFrage} title={t('daten.mandant.frage', { name: info.display_name })} action={t('daten.mandant.aktion')} passwort onconfirm={mandantLoeschen}>
  <p>{t('daten.mandant.was', { name: info.display_name })}</p>
  <p>{bereit ? t('daten.export.liegt_bereit') : t('daten.export.zuerst')}</p>
  <p class="quiet">{t('daten.pflicht')}</p>
</Confirm>
