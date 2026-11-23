<script lang="ts" module>
  // Mandanten exported today in this browser, so the deletion dialog can say the export is ready.
  const exportiert = new Map<string, string>()
</script>

<script lang="ts">
  // Daten: the export of the Mandant at any time, then deleting the Mandant or the Account.
  import { command, pending, type Warnung } from '../lib/api'
  import { app, laden, abgemeldet } from '../lib/app.svelte'
  import { t, datum } from '../lib/i18n.svelte'
  import { heute, type MandantInfo } from '../lib/mandant'
  import { go } from '../lib/router.svelte'
  import { toast } from '../lib/toast.svelte'
  import Sheet from '../lib/Sheet.svelte'
  import Confirm from '../lib/Confirm.svelte'
  import Refusal from '../lib/Refusal.svelte'

  let { info }: { info: MandantInfo } = $props()
  const zurueck = '#/konto/unternehmen'
  let link = $state<{ download_url: string; gueltig_bis: string } | null>(null)
  let error = $state<unknown>(null)
  let busy = $state(false)
  let mandantFrage = $state(false)
  let accountFrage = $state(false)
  const bereit = $derived(exportiert.get(info.mandant_id) === heute())

  async function exportieren() {
    busy = true
    error = null
    try {
      link = await pending('commands', 'mandant.exportieren')
      exportiert.set(info.mandant_id, heute())
    } catch (e) {
      error = e
    } finally {
      busy = false
    }
  }

  const zeigeWarnungen = (w?: Warnung[]) => w?.length && toast(w.map((x) => x.text).join(' '))

  async function mandantLoeschen(passwort: string) {
    const r: { warnungen?: Warnung[] } = await command('mandant.loeschen', { passwort })
    await laden()
    toast(t('daten.mandant.geloescht', { name: info.anzeigename }))
    zeigeWarnungen(r.warnungen)
    go(app.mandanten.length ? '/konto/unternehmen' : '/start')
  }

  async function accountLoeschen(passwort: string) {
    await command('account.loeschen', { passwort })
    abgemeldet()
    go('/anmelden')
  }
</script>

<Sheet title={t('daten.titel')} close={zurueck} trail={[[t('konto.titel'), zurueck]]}>
  <section aria-labelledby="export-h">
    <h3 id="export-h">{t('daten.export.titel')}</h3>
    <p class="quiet">{t('daten.export.text')}</p>
    {#if link}
      <p><a class="btn primary" href={link.download_url} download>{t('daten.export.herunterladen')}</a></p>
      <p class="quiet">{t('daten.export.gueltig', { zeit: datum(link.gueltig_bis, true) })}</p>
    {:else}
      <button type="button" class="btn primary" disabled={busy} onclick={exportieren}>{t('daten.export.aktion')}</button>
    {/if}
    <Refusal {error} />
  </section>
  <section class="danger" aria-labelledby="loeschen-h">
    <h3 id="loeschen-h">{t('daten.loeschen.titel')}</h3>
    <p><button type="button" class="btn" onclick={() => (mandantFrage = true)}>{t('daten.mandant.aktion')}</button></p>
    <p><button type="button" class="btn" onclick={() => (accountFrage = true)}>{t('daten.account.aktion')}</button></p>
  </section>
</Sheet>

<Confirm bind:open={mandantFrage} title={t('daten.mandant.frage', { name: info.anzeigename })} action={t('daten.mandant.aktion')} passwort onconfirm={mandantLoeschen}>
  <p>{t('daten.mandant.was', { name: info.anzeigename })}</p>
  <p>{bereit ? t('daten.export.liegt_bereit') : t('daten.export.zuerst')}</p>
  <p class="quiet">{t('daten.pflicht')}</p>
</Confirm>

<Confirm bind:open={accountFrage} title={t('daten.account.frage')} action={t('daten.account.aktion')} passwort onconfirm={accountLoeschen}>
  <p>{t('daten.account.was')}</p>
  <ul class="plain">{#each app.mandanten as m (m.mandant_id)}<li>{m.anzeigename}</li>{/each}</ul>
  <p>{bereit ? t('daten.export.liegt_bereit') : t('daten.export.zuerst')}</p>
  <p class="quiet">{t('daten.pflicht')}</p>
</Confirm>
