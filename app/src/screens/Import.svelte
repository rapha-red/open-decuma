<script lang="ts">
  // Bankdatei importieren (`#/eingang/import`): choose the Bankkonto, drop the file, see the result
  // (lines new, lines known, the balances) or the refusal with both balances, their dates and what
  // to do, exactly as the instance words it. A CSV file gets a second step (D-426 (11)): its columns
  // are recognised (a saved profile, else proposed from the file), only a column Decuma is unsure
  // of is asked, the full mapping folds away. The file is read as data only and sent unchanged.
  import { command, query, type Schemas, type Warnung } from '../lib/api'
  import { zaehlen } from '../lib/app.svelte'
  import { t, datum } from '../lib/i18n.svelte'
  import { tip } from '../lib/tip'
  import { cent, dezimal, geld, zurueck } from '../lib/buch'
  import type { Bankkonto } from '../lib/bank'
  import type { Key } from '../lib/strings'
  import Sheet from '../lib/Sheet.svelte'
  import Refusal from '../lib/Refusal.svelte'
  import Warnungen from '../lib/Warnungen.svelte'
  import Naechster from '../lib/Naechster.svelte'
  import Icon from '../lib/Icon.svelte'

  const schliessen = zurueck('/eingang')
  let konten = $state<Bankkonto[] | null>(null)
  let kontoId = $state('')
  let error = $state<unknown>(null)
  query('bank_account.list', {}).then(
    (k) => {
      konten = k.bank_accounts.filter((x) => !x.closed_on)
      if (konten.length) kontoId = konten[0].bank_account_id
    },
    (e) => (error = e),
  )

  let datei = $state<File | null>(null)
  let art = $state<'camt' | 'mt940' | 'csv' | null>(null)
  let schluessel = ''
  let ziehen = $state(false)
  let input = $state<HTMLInputElement>()
  let ergebnis = $state<(Schemas['Import'] & { warnings?: Warnung[] }) | null>(null)
  let busy = $state(false)
  /** CSV, second step: the recognised columns, the questions of the first recognition (they stay
   * shown once answered) and the answers given. */
  type Erkennung = Schemas['Spaltenerkennung']
  type Feld = Schemas['Feld']
  let erkennung = $state<Erkennung | null>(null)
  let fragen = $state<Erkennung['questions']>([])
  let antworten = $state<{ columns: Partial<Record<Feld, number>>; date_format?: Schemas['Datumsformat'] }>({ columns: {} })
  /** For a CSV file without a balance column: the closing balance of the statement, if known. */
  let endsaldo = $state('')
  const ohneSaldo = $derived(art === 'csv' && erkennung?.profile.columns.saldo == null)
  const FELDER: [Feld, string][] = [['posting_date', 'buchungstag'], ['value_date', 'valuta'], ['amount', 'betrag'], ['saldo', 'saldo'], ['name', 'name'], ['remittance_info', 'verwendungszweck']]
  const feldName = (f: Feld) => t(`profil.spalte.${FELDER.find((x) => x[0] === f)?.[1] ?? f}` as Key)
  const API_FELD: Record<Feld, keyof Schemas['Spalten']> = { posting_date: 'posting_date', value_date: 'value_date', amount: 'amount', saldo: 'saldo', name: 'name', iban: 'iban', remittance_info: 'remittance_info' }
  const spalteVon = (f: Feld) => erkennung?.profile.columns[API_FELD[f]] as number | null | undefined
  /** A column as the person knows it: its heading, else its number, with the value of the first line. */
  const spalte = (n: number) => {
    const kopf = erkennung?.headings[n - 1] || t('spalten.nr', { n })
    const wert = erkennung?.sample[n - 1]
    return wert ? `${kopf} (${wert})` : kopf
  }
  const anzahl = $derived(erkennung ? Math.max(erkennung.headings.length, erkennung.sample.length) : 0)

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
    erkennung = null
    fragen = []
    antworten = { columns: {} }
  }
  /** Step 2 of a CSV file: recognise its columns, with the answers given so far. */
  async function erkennen() {
    if (!datei || !kontoId) return
    busy = true
    error = null
    try {
      erkennung = await query('bank_file.recognize', { bank_account_id: kontoId, content: await base64(datei), answers: antworten })
      if (!fragen.length) fragen = erkennung.questions
    } catch (e) {
      error = e
    } finally {
      busy = false
    }
  }
  function antworte(f: Feld | 'date_format', v: string) {
    if (f === 'date_format') antworten.date_format = v as Schemas['Datumsformat']
    else antworten.columns[f] = Number(v)
    erkennen()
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
      const csv = art === 'csv' && erkennung
      ergebnis = await command('bank_file.import', { bank_account_id: kontoId, content: await base64(datei), profile_id: csv && erkennung!.profile_id ? erkennung!.profile_id : undefined, answers: csv && !erkennung!.profile_id ? antworten : undefined, closing_balance: ohneSaldo && endsaldo.trim() ? dezimal(cent(endsaldo) ?? 0) : undefined }, { idempotencyKey: schluessel })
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
    erkennung = null
    if (input) {
      input.value = ''
      input.click()
    }
  }
  const FORMAT: Record<string, string> = { 'camt.053.001.08': 'camt.053', mt940: 'MT940', csv: 'CSV', api: 'API' }
</script>

<Sheet title={t('import.titel')} sub={t('import.sub')} close={schliessen} trail={[[t('nav.eingang'), schliessen]]}>
  <input bind:this={input} hidden type="file" accept=".xml,.csv,.txt,.sta,.mt940" data-testid="bankdatei" onchange={(e) => nehmen(e.currentTarget.files)} />
  {#if konten && !konten.length}
    <Naechster text={t('import.ohne_konto')} action={t('bank.anlegen')} href="#/konto/automatisierung/schnittstellen/bankkonto" attn />
  {:else if konten}
    {#if !ergebnis && !erkennung}
      <div class="field">
        <label for="imp-konto">{t('import.bankkonto')}</label>
        <select id="imp-konto" value={kontoId} onchange={(e) => (kontoId = e.currentTarget.value)}>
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
    {:else if erkennung && !ergebnis}
      <!-- Step 2 of a CSV file: the columns as recognised; a question only where Decuma is unsure. -->
      <section class="zuordnung" aria-labelledby="imp-spalten" data-testid="spalten">
        <p id="imp-spalten" class="state ok">{erkennung.profile_name ? t('spalten.erkannt.wie', { profil: erkennung.profile_name }) : t('spalten.erkannt')}</p>
        {#each fragen as q (q.kind === 'column' ? q.field : 'date_format')}
          {#if q.kind === 'column'}
            <label class="field"><span>{t('spalten.frage', { feld: feldName(q.field) })}</span>
              <select value={String(spalteVon(q.field) ?? '')} onchange={(e) => antworte(q.field, e.currentTarget.value)} data-testid={`frage-${q.field}`}>
                {#each q.columns as n (n)}<option value={String(n)}>{spalte(n)}</option>{/each}
              </select>
            </label>
          {:else}
            <label class="field"><span>{t('spalten.frage.datum', { wert: erkennung.sample[(erkennung.profile.columns.posting_date ?? 1) - 1] ?? '' })}</span>
              <select value={erkennung.profile.datumsformat} onchange={(e) => antworte('date_format', e.currentTarget.value)} data-testid="frage-date_format">
                {#each q.formats as f (f)}<option>{f}</option>{/each}
              </select>
            </label>
          {/if}
        {/each}
        <details class="alle">
          <summary class="link-btn">{t('spalten.alle')}</summary>
          <div class="satz zwei">
            {#each FELDER as [f] (f)}
              <label class="field"><span>{feldName(f)}</span>
                <select value={String(spalteVon(f) ?? '')} onchange={(e) => antworte(f, e.currentTarget.value)}>
                  {#if f !== 'posting_date' && f !== 'amount'}<option value="" disabled>{t('spalten.keine')}</option>{/if}
                  {#each Array.from({ length: anzahl }, (_, i) => i + 1) as n (n)}<option value={String(n)}>{spalte(n)}</option>{/each}
                </select>
              </label>
            {/each}
          </div>
        </details>
        {#if !erkennung.profile_id}<p class="quiet small">{t('spalten.merkt')}</p>{/if}
        {#if ohneSaldo}
          <label class="field"><span use:tip={t('import.endsaldo_angeben.tip')}>{t('import.endsaldo_angeben')}</span><input bind:value={endsaldo} inputmode="decimal" data-testid="endsaldo" /></label>
        {/if}
      </section>
    {/if}

    {#if error}
      <section class="import-fehler" aria-labelledby="imp-fehler">
        <h3 id="imp-fehler">{t('import.abgelehnt')}</h3>
        <Refusal {error} />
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
      {#if erkennung}
        <button type="button" class="btn" onclick={() => ((erkennung = null), (error = null))}>{t('aktion.zurueck')}</button>
      {:else}
        <a class="btn" href={schliessen}>{t('aktion.abbrechen')}</a>
      {/if}
      {#if art === 'csv' && !erkennung}
        <button type="button" class="btn primary" disabled={!datei || !kontoId || busy} onclick={erkennen}>{t('aktion.weiter')}</button>
      {:else}
        <button type="button" class="btn primary" disabled={!datei || !kontoId || busy} onclick={importieren}>{t('import.aktion')}</button>
      {/if}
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
  .zuordnung {
    display: grid;
    gap: var(--s3);
  }
  .facts {
    grid-template-columns: minmax(0, 1fr);
  }
</style>
