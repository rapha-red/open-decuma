<script lang="ts">
  // Konto > Unternehmen > ELSTER-Zertifikat (flag `eric`): store and remove the own certificate.
  // Neither the file nor the PIN is ever read back; both leave this form on every answer.
  import { command, query, type Schemas } from '../lib/api'
  import { t, datum } from '../lib/i18n.svelte'
  import { toast } from '../lib/toast.svelte'
  import Sheet from '../lib/Sheet.svelte'
  import Refusal from '../lib/Refusal.svelte'
  import Passwort from '../lib/Passwort.svelte'

  const basis = '#/konto/unternehmen'
  let s = $state<Schemas['ElsterStatus'] | null>(null)
  let error = $state<unknown>(null)
  let busy = $state(false)
  let datei = $state<FileList | null>(null)
  let pin = $state('')
  let pw = $state('')
  let gelesen = $state(false)
  const laden = () => query('elster.status', {}).then((x) => (s = x), (x) => (error = x))
  laden()
  const offen = $derived(s?.duties.filter((d) => !d.met) ?? [])

  async function tun(fn: () => Promise<unknown>) {
    busy = true
    error = null
    try {
      await fn()
      toast(t('toast.gespeichert'))
      gelesen = false
      datei = null
    } catch (x) {
      error = x
    } finally {
      pin = pw = ''
      busy = false
    }
    await laden()
  }
  const speichern = () =>
    tun(async () => {
      const bytes = new Uint8Array(await datei![0].arrayBuffer())
      const content = btoa(Array.from(bytes, (b) => String.fromCharCode(b)).join(''))
      await command('elster.certificate_set', { content, pin, password: pw, notice_acknowledged: gelesen })
    })
</script>

<Sheet title={t('elster.titel')} sub={t('elster.sub')} close={basis} trail={[[t('konto.titel'), '#/konto'], [t('konto.tab.unternehmen'), basis]]}>
  <Refusal {error} />
  {#if s}
    {#if s.mode === 'test'}<p class="note attn">{t('elster.test')}</p>{/if}
    <p data-testid="elster-stand">{s.certificate ? t('elster.hinterlegt', { datum: datum(s.certificate.stored_at), n: s.certificate.uses, bis: datum(s.certificate.valid_until), f: s.certificate.fingerprint }) : t('elster.keins')}</p>
    {#if offen.length}
      <h3>{t('elster.offen')}</h3>
      <ul>{#each offen as d (d.code)}<li>{d.text}</li>{/each}</ul>
    {/if}
    <form onsubmit={(e) => (e.preventDefault(), speichern())}>
      <label class="field"><span>{t('elster.datei')}</span><input type="file" accept=".pfx,.p12" bind:files={datei} required /></label>
      <Passwort id="elster-pin" label={t('elster.pin')} bind:value={pin} autocomplete="new-password" />
      <p class="quiet">{t('elster.sicher')}</p>
      <Passwort id="elster-pw" label={t('feld.aktuelles_passwort')} bind:value={pw} autocomplete="current-password" />
      <label class="check"><input type="checkbox" bind:checked={gelesen} /><span>{t('elster.hinweis')}</span></label>
      {#if s.notice_url}<p><a href={s.notice_url} target="_blank" rel="noreferrer noopener">{t('elster.hinweis.lesen')}</a></p>{/if}
      <div class="actions left">
        <button class="btn primary" disabled={busy || !datei?.length || !pin || !pw || !gelesen}>{t('elster.speichern')}</button>
        {#if s.certificate}<button type="button" class="btn" disabled={busy || !pw} onclick={() => tun(() => command('elster.certificate_remove', { password: pw }))}>{t('elster.entfernen')}</button>{/if}
      </div>
    </form>
  {/if}
</Sheet>
