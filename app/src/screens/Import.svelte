<script lang="ts">
  // Bankdatei importieren (`#/eingang/import`): choose the Bankkonto, drop the file, see the result
  // (lines new, lines known, the balances) or the refusal with both balances, their dates and what
  // to do, exactly as the instance words it. A CSV file needs a mapping profile; the one remembered
  // on the Bankkonto is preselected. The file is read as data only and sent unchanged.
  import { command, query, type Schemas, type Warnung } from '../lib/api'
  import { zaehlen } from '../lib/app.svelte'
  import { t, datum } from '../lib/i18n.svelte'
  import { tip } from '../lib/tip'
  import { cent, dezimal, geld, zurueck } from '../lib/buch'
  import type { Bankkonto, Bankprofil } from '../lib/bank'
  import Sheet from '../lib/Sheet.svelte'
  import Refusal from '../lib/Refusal.svelte'
  import Warnungen from '../lib/Warnungen.svelte'
  import Naechster from '../lib/Naechster.svelte'
  import Icon from '../lib/Icon.svelte'

  const schliessen = zurueck('/eingang')
  let konten = $state<Bankkonto[] | null>(null)
  let profile = $state<Bankprofil[]>([])
  let kontoId = $state('')
  let profilId = $state('')
  let error = $state<unknown>(null)
  Promise.all([query('bank_account.list', {}), query('bank_profile.list', {})]).then(
    ([k, p]) => {
      konten = k.bank_accounts.filter((x) => !x.closed_on)
      profile = p
      if (konten.length) waehle(konten[0].bank_account_id)
    },
    (e) => (error = e),
  )
  function waehle(id: string) {
    kontoId = id
    profilId = konten?.find((k) => k.bank_account_id === id)?.profile_id ?? profile[0]?.profile_id ?? ''
  }

  let datei = $state<File | null>(null)
  let art = $state<'camt' | 'mt940' | 'csv' | null>(null)
  let schluessel = ''
  let ziehen = $state(false)
  let input = $state<HTMLInputElement>()
  let ergebnis = $state<(Schemas['Import'] & { warnings?: Warnung[] }) | null>(null)
  let busy = $state(false)
  /** The chosen profile names no headings yet (saved before they were required): confirmed here once. */
  let uebernehmen = $state(false)
  /** For a CSV profile without a balance column: the closing balance of the statement, if known. */
  let endsaldo = $state('')
  const ohneSaldo = $derived(art === 'csv' && profile.find((x) => x.profile_id === profilId)?.profile.columns.saldo == null)
  const ohneKopf = $derived.by(() => {
    const p = profile.find((x) => x.profile_id === profilId)?.profile
    return art === 'csv' && !!p && !p.ueberschriften && !p.ohne_ueberschriften
  })

  /** The format as the instance recognises it, so that a CSV file asks for its profile. */
  async function nehmen(files: FileList | null) {
    const f = files?.[0]
    if (!f) return
    const kopf = (await f.slice(0, 4096).text()).trimStart()
    art = kopf.startsWith('<') ? 'camt' : /:20:/.test(kopf) && /:60[FM]:/.test(kopf) ? 'mt940' : 'csv'
    datei = f
    schluessel = crypto.randomUUID()
    ergebnis = null
    error = null
  }
  const base64 = (f: File) =>
    new Promise<string>((ok, fail) => {
      const r = new FileReader()
      r.onload = () => ok(String(r.result).split(',')[1] ?? '')
      r.onerror = () => fail(r.error)
      r.readAsDataURL(f)
    })

  async function importieren() {
    if (!datei || !kontoId) return
    busy = true
    if (error) schluessel = crypto.randomUUID()
    error = null
    try {
      ergebnis = await command('bank_file.import', { bank_account_id: kontoId, content: await base64(datei), profile_id: art === 'csv' ? profilId || undefined : undefined, ueberschriften_uebernehmen: (ohneKopf && uebernehmen) || undefined, closing_balance: ohneSaldo && endsaldo.trim() ? dezimal(cent(endsaldo) ?? 0) : undefined }, { idempotencyKey: schluessel })
      zaehlen()
    } catch (e) {
      error = e
    } finally {
      busy = false
    }
  }
  /** After a refusal or a result: the next file, for the same Bankkonto. */
  function andere() {
    datei = null
    art = null
    ergebnis = null
    error = null
    if (input) {
      input.value = ''
      input.click()
    }
  }
  const FORMAT: Record<string, string> = { 'camt.053.001.08': 'camt.053', mt940: 'MT940', csv: 'CSV', api: 'API' }
</script>

<Sheet title={t('import.titel')} sub={t('import.sub')} close={schliessen} trail={[[t('nav.eingang'), schliessen]]}>
  {#if konten && !konten.length}
    <Naechster text={t('import.ohne_konto')} action={t('bank.anlegen')} href="#/konto/automatisierung/schnittstellen/bankkonto" attn />
  {:else if konten}
    {#if !ergebnis}
      <div class="field">
        <label for="imp-konto">{t('import.bankkonto')}</label>
        <select id="imp-konto" value={kontoId} onchange={(e) => waehle(e.currentTarget.value)}>
          {#each konten as k (k.bank_account_id)}<option value={k.bank_account_id}>{k.name} · {k.iban}</option>{/each}
        </select>
      </div>
      <div
        class="drop"
        class:ziehen
        role="region"
        aria-label={t('import.ablegen')}
        ondragover={(e) => (e.preventDefault(), (ziehen = true))}
        ondragleave={() => (ziehen = false)}
        ondrop={(e) => {
          e.preventDefault()
          ziehen = false
          nehmen(e.dataTransfer?.files ?? null)
        }}
      >
        <Icon name="hochladen" size={28} />
        {#if datei}
          <p data-testid="import-datei"><strong>{datei.name}</strong> · {t(`import.art.${art!}`)}</p>
          <button type="button" class="link-btn" onclick={andere}>{t('import.andere_datei')}</button>
        {:else}
          <h2>{t('import.ablegen')}</h2>
          <p class="quiet">{t('import.formate')}</p>
          <button type="button" class="btn" onclick={() => input?.click()}>{t('import.datei')}</button>
        {/if}
      </div>
      <input bind:this={input} hidden type="file" accept=".xml,.csv,.txt,.sta,.mt940" data-testid="bankdatei" onchange={(e) => nehmen(e.currentTarget.files)} />
      {#if art === 'csv'}
        <div class="field">
          <label for="imp-profil" use:tip={t('import.profil.tip')}>{t('import.profil')}</label>
          <select id="imp-profil" bind:value={profilId}>
            {#each profile as p (p.profile_id)}<option value={p.profile_id}>{p.name}</option>{/each}
          </select>
          <a class="small" href="#/eingang/einstellungen">{t('import.profil.bearbeiten')}</a>
        </div>
        {#if ohneSaldo}
          <label class="field"><span use:tip={t('import.endsaldo_angeben.tip')}>{t('import.endsaldo_angeben')}</span><input bind:value={endsaldo} inputmode="decimal" data-testid="endsaldo" /></label>
        {/if}
        {#if ohneKopf}
          <label class="check"><input type="checkbox" bind:checked={uebernehmen} data-testid="ueberschriften-uebernehmen" /><span use:tip={t('import.ueberschriften_uebernehmen.tip')}>{t('import.ueberschriften_uebernehmen')}</span></label>
        {/if}
      {/if}
    {/if}

    {#if error}
      <section class="import-fehler" aria-labelledby="imp-fehler">
        <h3 id="imp-fehler">{t('import.abgelehnt')}</h3>
        <Refusal {error} />
        {#if ohneKopf && !uebernehmen}<label class="check"><input type="checkbox" bind:checked={uebernehmen} /><span>{t('import.ueberschriften_uebernehmen')}</span></label>{/if}
        <button type="button" class="btn" onclick={andere}>{t('import.andere_datei')}</button>
      </section>
    {/if}

    {#if ergebnis}
      <section aria-labelledby="imp-ok" data-testid="import-ergebnis">
        <h3 id="imp-ok">{ergebnis.rows_new === 1 ? t('import.ergebnis.eins') : t('import.ergebnis', { n: ergebnis.rows_new })}</h3>
        <dl class="facts">
          <div class="fact"><dt>{t('import.format')}</dt><dd>{FORMAT[ergebnis.format] ?? ergebnis.format}</dd></div>
          <div class="fact"><dt>{t('import.neu')}</dt><dd data-testid="zeilen-neu">{ergebnis.rows_new}</dd></div>
          <div class="fact"><dt use:tip={t('import.bekannt.tip')}>{t('import.bekannt')}</dt><dd data-testid="zeilen-bekannt">{ergebnis.rows_known}</dd></div>
          {#if ergebnis.rows_presented}<div class="fact"><dt use:tip={t('import.vorgelegt.tip')}>{t('import.vorgelegt')}</dt><dd data-testid="zeilen-vorgelegt">{ergebnis.rows_presented}</dd></div>{/if}
          <div class="fact"><dt>{t('import.anfangssaldo')}</dt><dd>{ergebnis.opening_balance ? `${geld(ergebnis.opening_balance.amount)} · ${datum(ergebnis.opening_balance.date)}` : t('import.ohne_saldo')}</dd></div>
          <div class="fact"><dt>{t('import.endsaldo')}</dt><dd>{ergebnis.closing_balance ? `${geld(ergebnis.closing_balance.amount)} · ${datum(ergebnis.closing_balance.date)}` : t('import.ohne_saldo')}</dd></div>
          <div class="fact"><dt>{t('import.saldo')}</dt><dd data-testid="saldo">{geld(ergebnis.saldo.amount)} · {datum(ergebnis.saldo.date)}</dd></div>
        </dl>
        {#if ergebnis.closing_balance}<p class="quiet">{t('import.lueckenlos')}</p>{/if}
        <!-- Without balances the warning says it once; the closing balance is entered at the Bankkonto. -->
        <Warnungen warnungen={ergebnis.warnings} />
        {#if !ergebnis.closing_balance}<p><a class="btn" href="#/konto/automatisierung/schnittstellen/bankkonto" data-testid="schlusssaldo-eintragen">{t('import.schlusssaldo_eintragen')}</a></p>{/if}
      </section>
    {/if}
  {/if}
  {#snippet foot()}
    {#if ergebnis}
      <button type="button" class="btn" onclick={andere}>{t('import.weitere')}</button>
      <a class="btn primary" href="#/ausgaben/zahlungen">{t('import.zu_zahlungen')}</a>
    {:else}
      <a class="btn" href={schliessen}>{t('aktion.abbrechen')}</a>
      <button type="button" class="btn primary" disabled={!datei || !kontoId || busy} onclick={importieren}>{t('import.aktion')}</button>
    {/if}
  {/snippet}
</Sheet>

<style>
  .import-fehler {
    display: grid;
    gap: var(--s3);
    justify-items: start;
    margin-top: var(--s4);
  }
  .facts {
    grid-template-columns: minmax(0, 1fr);
  }
</style>
