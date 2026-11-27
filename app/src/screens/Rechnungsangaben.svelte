<script lang="ts">
  // Rechnungsangaben (`#/einnahmen/rechnungen/angaben`): the logo (upload, replace, remove), the
  // sender as it is printed, the pattern and next number of the Nummernkreis (settable until the
  // first Rechnung is issued) and the default payment terms.
  import { command, hochladen, query } from '../lib/api'
  import { t } from '../lib/i18n.svelte'
  import { go } from '../lib/router.svelte'
  import { toast } from '../lib/toast.svelte'
  import { logo, type Rechnungsangaben } from '../lib/einnahmen.svelte'
  import Sheet from '../lib/Sheet.svelte'
  import Refusal from '../lib/Refusal.svelte'
  import Icon from '../lib/Icon.svelte'

  let { close, trail }: { close: string; trail: [string, string][] } = $props()
  const FELDER = ['name', 'strasse', 'plz', 'ort', 'email', 'telefon', 'iban', 'bic', 'steuernummer', 'ust_idnr'] as const
  /** The API name of a form field. */
  const API: Record<string, keyof Rechnungsangaben['sender']> = { strasse: 'street', plz: 'postal_code', ort: 'city', telefon: 'phone' }
  const api = (k: string) => API[k] ?? (k as keyof Rechnungsangaben['sender'])
  let a = $state<Rechnungsangaben | null>(null)
  let abs = $state<Record<string, string>>({})
  let muster = $state('')
  let naechste = $state('')
  let ziel = $state('')
  let bild = $state<string | null>(null)
  let error = $state<unknown>(null)
  let busy = $state(false)
  let input = $state<HTMLInputElement>()

  async function laden() {
    try {
      a = await query('invoice_details.get', {})
      abs = Object.fromEntries(FELDER.map((k) => [k, a!.sender[api(k)] ?? '']))
      muster = a.sample
      naechste = String(a.next_number)
      ziel = a.zahlungsziel_tage == null ? '' : String(a.zahlungsziel_tage)
      bild = await logo(a.logo)
    } catch (e) {
      error = e
    }
  }
  laden()
  async function setzeLogo(hash: string | null) {
    error = null
    try {
      await command('invoice_details.set', { logo: hash })
      toast(t(hash ? 'ra.logo.gesetzt' : 'ra.logo.entfernt'))
      await laden()
    } catch (e) {
      error = e
    }
  }
  async function datei(files: FileList | null) {
    const f = files?.[0]
    if (!f) return
    try {
      await setzeLogo((await hochladen(f)).hash)
    } catch (e) {
      error = e
    }
  }
  async function speichern(e: SubmitEvent) {
    e.preventDefault()
    busy = true
    error = null
    try {
      const nummer = Number(naechste)
      // Bank details and tax numbers are administration: their own Command, sent only when changed.
      const BANK = ['iban', 'bic', 'steuernummer', 'ust_idnr', 'email']
      const wert = (k: string) => abs[k].trim() || null
      const geaendert = BANK.filter((k) => wert(k) !== (a!.sender[api(k)] ?? null))
      if (geaendert.length) await command('invoice_details.set_sender_identity', Object.fromEntries(geaendert.map((k) => [k, wert(k)])))
      await command('invoice_details.set', {
        sender: Object.fromEntries(Object.keys(abs).filter((k) => !BANK.includes(k)).map((k) => [api(k), wert(k)])),
        sample: muster !== a!.sample ? muster : undefined,
        next_number: nummer !== a!.next_number ? nummer : undefined,
        zahlungsziel_tage: ziel === '' ? undefined : Number(ziel),
      })
      toast(t('ra.gespeichert'))
      go(close)
    } catch (err) {
      error = err
    } finally {
      busy = false
    }
  }
</script>

<Sheet title={t('ra.titel')} sub={t('ra.zeile')} {close} {trail}>
  {#if a}
    <div class="field">
      <span class="label">{t('ra.logo')}</span>
      <div class="logo-box">{#if bild}<img src={bild} alt={t('ra.logo.alt')} />{:else}<span class="quiet small">{t('ra.logo.keins')}</span>{/if}</div>
      <div class="actions left">
        <button type="button" class="btn" onclick={() => input?.click()}><Icon name="hochladen" size={18} />{t(a.logo ? 'ra.logo.ersetzen' : 'ra.logo.hochladen')}</button>
        {#if a.logo}<button type="button" class="btn" onclick={() => setzeLogo(null)}>{t('ra.logo.entfernen')}</button>{/if}
      </div>
      <input bind:this={input} hidden type="file" accept="image/png,image/jpeg" data-testid="logo" onchange={(e) => datei(e.currentTarget.files)} />
      <p class="quiet small">{t('ra.logo.zeile')}</p>
    </div>
    <form id="ra-form" onsubmit={speichern}>
      <h3>{t('ra.absender')}</h3>
      <div class="paar">
        {#each FELDER as k (k)}<label class="field"><span>{t(`ra.f.${k}`)}</span><input bind:value={abs[k]} autocomplete="off" /></label>{/each}
      </div>
      <h3>{t('ra.nummernkreis')}</h3>
      <div class="paar">
        <label class="field"><span>{t('ra.muster')}</span><input class="mono" bind:value={muster} autocomplete="off" /></label>
        <label class="field"><span>{t('ra.naechste')}</span><input type="number" min="1" bind:value={naechste} /></label>
      </div>
      <p class="quiet small" data-testid="beispiel">{t('ra.beispiel', { nr: a.example })}</p>
      <label class="field"><span>{t('re.ziel')}</span><input type="number" min="0" bind:value={ziel} placeholder="14" /></label>
    </form>
  {/if}
  <Refusal {error} />
  {#snippet foot()}
    <a class="btn" href={close}>{t('aktion.abbrechen')}</a>
    <button type="submit" form="ra-form" class="btn primary" disabled={busy || !a}>{t('aktion.speichern')}</button>
  {/snippet}
</Sheet>

<style>
  .logo-box {
    display: grid;
    place-items: center;
    min-height: 96px;
    padding: var(--s3);
    border: 1px dashed var(--dot);
    border-radius: var(--r);
  }
  .logo-box img {
    max-width: 220px;
    max-height: 72px;
    object-fit: contain;
  }
</style>
