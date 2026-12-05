<script lang="ts">
  // Konto > Unternehmen > Bank: the ways bank data arrives in this build, exactly as the instance
  // names them (file import and the API; no connection that does not exist), the Bankzugänge where
  // the installation has a provider for them (#42), and the Bankkonten with Konto, balance and the
  // remembered profile: add, change, close.
  import { command, query, type Schemas, type Warnung } from '../lib/api'
  import { t, datum } from '../lib/i18n.svelte'
  import { toast } from '../lib/toast.svelte'
  import { tip } from '../lib/tip'
  import { cent, dezimal, eingabe, geld } from '../lib/buch'
  import { heute } from '../lib/mandant'
  import type { Bankkonto, Bankprofil } from '../lib/bank'
  import Sheet from '../lib/Sheet.svelte'
  import Refusal from '../lib/Refusal.svelte'
  import Confirm from '../lib/Confirm.svelte'
  import Warnungen from '../lib/Warnungen.svelte'
  import Bankzugaenge from '../lib/Bankzugaenge.svelte'
  import { verfuegbar } from '../lib/bankzugang'
  import { verwaltet } from '../lib/app.svelte'

  const zurueck = '#/konto/unternehmen'
  let konten = $state<Bankkonto[]>([])
  let wege = $state<Schemas['BankWeg'][]>([])
  let profile = $state<Bankprofil[]>([])
  let error = $state<unknown>(null)
  const laden = () =>
    Promise.all([query('bank_account.list', {}), query('bank_profile.list', {})]).then(
      ([k, p]) => ((konten = k.bank_accounts), (wege = k.wege), (profile = p)),
      (e) => (error = e),
    )
  laden()

  /** The form: a new Bankkonto (`id` empty) or a change of one. */
  let form = $state<{ id: string; name: string; iban: string; konto: string; anfangssaldo: string; eroeffnet_am: string; waehrung: string; anfangssaldo_eur: string } | null>(null)
  let busy = $state(false)
  let warnungen = $state<Warnung[]>([])
  const neu = () => (form = { id: '', name: '', iban: '', konto: '1800', anfangssaldo: eingabe(0), eroeffnet_am: heute(), waehrung: 'EUR', anfangssaldo_eur: '' })
  const aendern = (k: Bankkonto) => (form = { id: k.bank_account_id, name: k.name, iban: k.iban, konto: k.konto, anfangssaldo: eingabe(cent(String(k.opening_balance))), eroeffnet_am: k.opened_on, waehrung: k.currency, anfangssaldo_eur: '' })
  async function speichern(e: SubmitEvent) {
    e.preventDefault()
    if (!form) return
    busy = true
    error = null
    warnungen = []
    try {
      const saldo = dezimal(cent(form.anfangssaldo) ?? 0)
      const iban = form.iban.replace(/\s/g, '').toUpperCase()
      let r: { warnings?: Warnung[] }
      const w = form.waehrung.trim().toUpperCase() || 'EUR'
      const fremd = w !== 'EUR' && cent(form.anfangssaldo_eur) !== null ? { anfangssaldo_eur: dezimal(cent(form.anfangssaldo_eur) ?? 0) } : {}
      if (!form.id) r = await command('bank_account.create', { name: form.name.trim(), iban, konto: form.konto.trim() || undefined, opening_balance: saldo, opened_on: form.eroeffnet_am, currency: w, ...fremd })
      else {
        const k = konten.find((x) => x.bank_account_id === form!.id)!
        r = await command('bank_account.update', {
          bank_account_id: k.bank_account_id,
          name: form.name.trim() !== k.name ? form.name.trim() : undefined,
          iban: iban !== k.iban ? iban : undefined,
          konto: form.konto.trim() !== k.konto ? form.konto.trim() : undefined,
          opening_balance: saldo !== dezimal(cent(String(k.opening_balance)) ?? 0) ? saldo : undefined,
          opened_on: form.eroeffnet_am !== k.opened_on ? form.eroeffnet_am : undefined,
        })
      }
      toast(t('toast.gespeichert'))
      warnungen = r.warnings ?? []
      form = null
      await laden()
    } catch (err) {
      error = err
    } finally {
      busy = false
    }
  }

  let schliessen = $state<Bankkonto | null>(null)
  let zu = $state(false)
  let am = $state(heute())
  async function schliessenBestaetigt() {
    await command('bank_account.close', { bank_account_id: schliessen!.bank_account_id, closed_on: am })
    toast(t('bank.geschlossen'))
    await laden()
  }
  const WEG: Record<string, [string, string]> = { datei_import: ['#/eingang/import', 'bank.weg.datei'], api: ['#/konto/automatisierung/schnittstellen/schluessel', 'bank.weg.api'] }
  const profilName = (id: string | null | undefined) => profile.find((p) => p.profile_id === id)?.name
  /** The closing balance of the statement for an import without balances, per Rückfrage. */
  let endsaldo = $state<Record<string, string>>({})
  async function pruefen(e: SubmitEvent, konto: string, id: string) {
    e.preventDefault()
    error = null
    try {
      await command('bank_import.check_balance', { bank_account_id: konto, delivery_id: id, closing_balance: dezimal(cent(endsaldo[id] ?? '') ?? 0) })
      toast(t('bank.geprueft'))
      await laden()
    } catch (err) {
      error = err
    }
  }
</script>

<Sheet title={t('bank.titel')} sub={t('bank.sub')} close={zurueck} trail={[[t('konto.titel'), zurueck], [t('konto.tab.unternehmen'), zurueck]]}>
  <h3 class="list-head">{t('bank.wege')}</h3>
  <ul class="rows">
    {#each wege as w (w.code)}
      <li class="row static weg" data-weg={w.code}>
        <span>{w.text}</span>
        {#if WEG[w.code]}<a class="btn" href={WEG[w.code][0]}>{t(WEG[w.code][1] as 'bank.weg.datei')}</a>{/if}
      </li>
    {/each}
  </ul>

  {#if verfuegbar()}
    <h3 class="list-head">{t('bzg.titel.mehrere')}</h3>
    <Bankzugaenge geaendert={laden} />
  {/if}

  <h3 class="list-head">{t('bank.konten')}</h3>
  <ul class="rows">
    {#each konten as k (k.bank_account_id)}
      <li class="konto" data-testid="bankkonto">
        <div>
          <strong>{k.name}</strong> · <span class="quiet" use:tip={t('bank.konto.tip')}>{t('bank.konto', { konto: k.konto })}</span>{#if k.closed_on}{' · '}<span class="quiet">{t('bank.geschlossen_am', { datum: datum(k.closed_on) })}</span>{/if}<br />
          <span class="mono small">{k.iban}</span><br />
          <span class="small">{t('bank.saldo', { betrag: geld(k.saldo.amount, k.currency), datum: datum(k.saldo.date) })}{#if k.euro_saldo != null}{' · '}<span use:tip={t('b6.euro_saldo.tip')}>{t('b6.euro_saldo', { betrag: geld(k.euro_saldo) })}</span>{/if}{#if profilName(k.profile_id)}{' · '}{t('bank.profil', { name: profilName(k.profile_id)! })}{/if}</span>
          {#each k.balance_not_checked as o (o.delivery_id)}
            <form class="pruefung" data-testid="saldo-nicht-geprueft" onsubmit={(e) => pruefen(e, k.bank_account_id, o.delivery_id)}>
              <p><span class="mark attn">{t('bank.saldo_nicht_geprueft', { von: datum(o.von ?? ''), bis: datum(o.bis ?? '') })}</span></p>
              <label class="field"><span>{t('bank.endsaldo', { datum: datum(o.bis ?? '') })}</span><input bind:value={endsaldo[o.delivery_id]} inputmode="decimal" required /></label>
              <button class="btn">{t('bank.pruefen')}</button>
            </form>
          {/each}
        </div>
        {#if !k.closed_on}
          <div class="actions">
            {#if verwaltet()}<a class="link-btn" href={`#/konto/unternehmen/bank/doppelt/${k.bank_account_id}`}>{t('bank.doppelt')}<span class="sr"> {k.name}</span></a>{/if}
            <button type="button" class="link-btn" onclick={() => aendern(k)}>{t('bank.aendern')}<span class="sr"> {k.name}</span></button>
            <button type="button" class="link-btn" onclick={() => ((schliessen = k), (zu = true))}>{t('bank.schliessen')}<span class="sr"> {k.name}</span></button>
          </div>
        {/if}
      </li>
    {:else}
      <li class="quiet">{t('bank.keine')}</li>
    {/each}
  </ul>

  {#if form}
    <form id="bank-form" onsubmit={speichern}>
      <h3>{form.id ? t('bank.aendern') : t('bank.anlegen')}</h3>
      <label class="field"><span>{t('bank.feld.name')}</span><input bind:value={form.name} required autocomplete="off" /></label>
      <label class="field"><span>{t('bank.feld.iban')}</span><input bind:value={form.iban} required autocomplete="off" class="mono" /></label>
      <label class="field"><span use:tip={t('bank.konto.tip')}>{t('bank.feld.konto')}</span><input bind:value={form.konto} inputmode="numeric" autocomplete="off" /></label>
      <div class="satz zwei">
        <label class="field"><span use:tip={t('bank.feld.anfangssaldo.tip')}>{t('bank.feld.anfangssaldo')}</span><input bind:value={form.anfangssaldo} inputmode="decimal" required /></label>
        <label class="field"><span>{t('bank.feld.eroeffnet_am')}</span><input type="date" bind:value={form.eroeffnet_am} required /></label>
      </div>
      {#if !form.id}
        <div class="satz zwei">
          <label class="field"><span use:tip={t('b6.waehrung.tip')}>{t('b6.waehrung')}</span><input bind:value={form.waehrung} maxlength="3" autocomplete="off" class="mono" /></label>
          {#if form.waehrung.trim().toUpperCase() !== 'EUR'}<label class="field"><span>{t('b6.anfangssaldo_eur')}</span><input bind:value={form.anfangssaldo_eur} inputmode="decimal" /></label>{/if}
        </div>
      {/if}
    </form>
  {/if}
  <Warnungen {warnungen} />
  <Refusal {error} />

  {#snippet foot()}
    {#if form}
      <button type="button" class="btn" onclick={() => (form = null)}>{t('aktion.abbrechen')}</button>
      <button type="submit" form="bank-form" class="btn primary" disabled={busy}>{t('aktion.speichern')}</button>
    {:else}
      <button type="button" class="btn primary" onclick={neu}>{t('bank.anlegen')}</button>
    {/if}
  {/snippet}
</Sheet>

<Confirm bind:open={zu} title={t('bank.schliessen.frage', { name: schliessen?.name ?? '' })} action={t('bank.schliessen')} onconfirm={schliessenBestaetigt}>
  <p>{t('bank.schliessen.zeile')}</p>
  <label class="field"><span>{t('bank.feld.geschlossen_am')}</span><input type="date" bind:value={am} required /></label>
</Confirm>

<style>
  .weg {
    grid-template-columns: minmax(0, 1fr) auto;
  }
  .pruefung {
    display: grid;
    gap: var(--s2);
    justify-items: start;
    margin-top: var(--s2);
  }
  .konto {
    display: flex;
    justify-content: space-between;
    align-items: flex-start;
    gap: var(--s3);
    padding: var(--s3) 0;
    border-bottom: var(--hairline);
  }
</style>
