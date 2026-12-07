<script lang="ts">
  // Where the bank sends the account holder back (#42, ADR 0058; `/bank/callback`, shown at
  // `#/bank/callback`): the answer of the bank (state and code, or error) was taken from the address
  // before the app started (lib/bankzugang.ts) and is never shown or logged. It completes the
  // Bankzugang only on the Mandant selected, the one the state names (never switching to it), and
  // shows the counts of the first read: neu, bekannt, vor Buchhaltungsbeginn; never a list of
  // duplicates. The instance refuses anyone but the person who started it.
  import { command, query, Problem, type Schemas, type Warnung } from '../lib/api'
  import { app } from '../lib/app.svelte'
  import { t } from '../lib/i18n.svelte'
  import { href } from '../lib/router.svelte'
  import { rueckkehr, ergebnis, startbar } from '../lib/bankzugang'
  import { begriff } from '../lib/begriff'
  import Refusal from '../lib/Refusal.svelte'
  import Warnungen from '../lib/Warnungen.svelte'

  type Ergebnis = Schemas['Completed'] & { warnings?: Warnung[] }
  const antwort = rueckkehr()
  let r = $state<Ergebnis | null>(null)
  let bank = $state('')
  let erneuert = $state(false)
  let error = $state<unknown>(null)
  let fremd = $state(false)

  async function abschliessen(a: NonNullable<typeof antwort>) {
    // The state begins with the Mandant it was started for: another one is not completed here.
    if (!app.mandant || !a.state?.startsWith(app.mandant.mandant_id + '.')) {
      fremd = true
      return
    }
    try {
      r = await command('bank_connection.complete', a.error ? { state: a.state!, error: a.error } : { state: a.state!, code: a.code })
      const z = (await query('bank_connection.list', {})).find((x) => x.bank_connection_id === r!.bank_connection_id)
      bank = z?.aspsp_name ?? ''
      erneuert = !!z?.renews
    } catch (e) {
      error = e
    }
  }
  if (antwort) abschliessen(antwort)
  // The code prompt of the step-up was cancelled: the bank's answer stays in this page (never
  // stored) and completes once the code is confirmed; a reload loses it, then "Erneut versuchen".
  const ohneCode = $derived(error instanceof Problem && error.code === 'second_factor_required')
  function fortsetzen() {
    error = null
    abschliessen(antwort!)
  }

  const konten = $derived(r?.sync?.accounts ?? [])
  const gelesen = $derived(konten.filter((k) => k.outcome === 'loaded'))
  const nicht = $derived(konten.filter((k) => k.outcome !== 'loaded' && k.outcome !== 'not_eligible'))
  const grund = (k: (typeof konten)[number]) =>
    k.outcome === 'bound_elsewhere' ? t('bzg.r.grund.bound_elsewhere') : k.outcome === 'iban_mismatch' ? t('bzg.r.grund.iban_mismatch') : (k.message ?? '')
  const nochmal = href('/konto/automatisierung/schnittstellen/bankkonto/verbinden', { von: '/konto/automatisierung/schnittstellen/bankkonto' })
</script>

<header class="bare-top"><span class="wordmark"><img src="/icon.svg" alt="" width="20" height="20" />Decuma</span></header>
<main class="narrow" id="main">
  {#if !antwort}
    <h1>{t('bzg.titel')}</h1>
    <p>{t('bzg.r.ohne')}</p>
    <p class="actions left"><a class="btn" href="#/konto/automatisierung/schnittstellen/bankkonto">{t('bzg.r.konten')}</a></p>
  {:else if fremd}
    <h1>{t('bzg.r.nicht')}</h1>
    <p class="note attn" role="alert">{t('bzg.r.fremd')}</p>
    <p class="actions left">{#if startbar()}<a class="btn primary" href={nochmal}>{t('bzg.r.nochmal')}</a>{/if}<a class="btn" href="#/konto/automatisierung/schnittstellen/bankkonto">{t('bzg.r.konten')}</a></p>
  {:else if error}
    <h1>{t('bzg.r.nicht')}</h1>
    <Refusal {error} />
    <p class="actions left">{#if ohneCode}<button class="btn primary" onclick={fortsetzen}>{t('bzg.r.fortsetzen')}</button>{:else if startbar()}<a class="btn primary" href={nochmal}>{t('bzg.r.nochmal')}</a>{/if}<a class="btn" href="#/konto/automatisierung/schnittstellen/bankkonto">{t('bzg.r.konten')}</a></p>
  {:else if !r}
    <h1>{t('bzg.r.laeuft')}</h1>
    <p class="quiet" role="status">{t('bzg.r.laeuft.zeile')}</p>
  {:else if r.state === 'active'}
    <h1>{t('bzg.r.ok', { bank })}</h1>
    <dl class="kv">
      <div><dt>{t(erneuert ? 'bzg.r.renew' : 'bzg.r.erster')}</dt><dd data-testid="bank-ergebnis">{ergebnis(gelesen)}</dd></div>
    </dl>
    {#each nicht as k (k.iban ?? k.name)}<p class="note attn">{t('bzg.r.nicht_gelesen', { konto: k.name ?? k.iban ?? '', grund: grund(k) })}</p>{/each}
    <!-- The counts say "bekannt" already; the open balance check waits on the Bank sheet. -->
    <Warnungen warnungen={r.warnings?.filter((w) => w.code !== 'zeilen_bekannt' && w.code !== 'saldo_nicht_geprueft')} />
    <p>{t('bzg.r.weiter')}</p>
    <p class="actions left"><a class="btn primary" href="#/eingang">{t('bzg.r.eingang')}</a><a class="btn" href="#/konto/automatisierung/schnittstellen/bankkonto">{t('bzg.r.konten')}</a></p>
  {:else}
    <h1>{r.end_reason?.startsWith('cancelled_at_bank') ? t('bzg.r.abbruch') : t('bzg.r.nicht')}</h1>
    <p>{r.end_reason === 'already_connected' ? t('bzg.r.schon') : t('bzg.r.nicht.zeile')}</p>
    <!-- The reasons the answer gives (a wrapper of the consent port adds its own); "not set up" is the heading already. -->
    <Warnungen warnungen={r.warnings?.filter((w) => w.code !== 'bank_connection_failed')} />
    <p class="actions left">{#if startbar()}<a class="btn primary" href={nochmal}>{t('bzg.r.nochmal')}</a>{/if}<a class="btn" href="#/eingang/import">{t('bzg.datei')}</a></p>
  {/if}
  {#if begriff() === 'mandant' && app.mandant}<p class="small quiet">{app.mandant.display_name}</p>{/if}
</main>
