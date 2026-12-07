<script lang="ts">
  import Glosse from '../lib/Glosse.svelte'
  // Zahlungen (`#/ausgaben/zahlungen`, a tab of Ausgaben): every Bankumsatz with its state
  // (offen, zugeordnet, Rückfrage), filters and the sums over what the filters show. A Bankumsatz
  // opens the Abgleich as a sheet below the list. "Alle passenden zuordnen" links every open
  // Bankumsatz marked "passt" to its one candidate in one step.
  import { untrack } from 'svelte'
  import { command, query } from '../lib/api'
  import { zaehlen } from '../lib/app.svelte'
  import { t, datum } from '../lib/i18n.svelte'
  import { seg, route, href, setQuery } from '../lib/router.svelte'
  import { toast } from '../lib/toast.svelte'
  import { geld, zurueck, dorthin } from '../lib/buch'
  import { liste as alle } from '../lib/liste'
  import { startbar } from '../lib/bankzugang'
  import { UMSATZ_ZUSTAENDE, type Bankkonto, type Umsatzsummen, type Umsatzzeile } from '../lib/bank'
  import type { Key } from '../lib/strings'
  import Table, { type Col } from '../lib/Table.svelte'
  import Naechster from '../lib/Naechster.svelte'
  import Refusal from '../lib/Refusal.svelte'
  import Abgleich from './Abgleich.svelte'
  import Bankzugaenge from '../lib/Bankzugaenge.svelte'

  const s = $derived(seg())
  let konten = $state<Bankkonto[]>([])
  let kontenDa = $state(false)
  query('bank_account.list', {}).then((r) => ((konten = r.bank_accounts), (kontenDa = true)), () => {})
  const cols = $derived<Col<Umsatzzeile>[]>([
    { key: 'name', label: t('zahlungen.wer'), main: true, value: (u) => u.name || u.remittance_info },
    { key: 'buchungstag', label: t('zahlungen.datum'), sort: true, date: true, value: (u) => datum(u.posting_date) },
    { key: 'state', label: t('zahlungen.abgleich'), options: UMSATZ_ZUSTAENDE.map((z) => [z, t(`umsatz.${z}` as Key)]), value: (u) => t(`umsatz.${u.state}` as Key) },
    ...(konten.length > 1 ? [{ key: 'bank_account_id', label: t('zahlungen.bankkonto'), hidden: true, options: konten.map((k) => [k.bank_account_id, k.name] as [string, string]), value: () => '' }] : []),
    { key: 'amount', label: t('eingang.betrag'), sort: true, num: true, value: (u) => (u.fremd ? `${geld(u.fremd.amount, u.fremd.currency)} · ${geld(u.amount)}` : geld(u.amount)) },
  ])
  let reload = $state(0)
  // Open Bankumsätze marked "passt": the count for "Alle passenden zuordnen".
  let passend = $state(0)
  let error = $state<unknown>(null)
  // Not matched yet (offen or Rückfrage): their count, and the oldest one the banner leads to.
  let offene = $state(0)
  let aelteste = $state<string | null>(null)
  function zaehleOffene() {
    alle<Umsatzzeile>('bank_transaction.list', { filter: { state: ['offen', 'rueckfrage'] }, seite: 1, pro: 1 }).then((p) => ((offene = p.gefiltert), (aelteste = p.rows[0]?.bank_transaction_id ?? null)), () => {})
  }
  // Newest first like the other lists; the banner works from the oldest.
  let sortiert = false
  $effect(() => {
    if (sortiert) return
    sortiert = true
    if (!route.query.sort) untrack(() => setQuery({ sort: '-posting_date' }))
  })
  function zaehlePassende() {
    query('bank_transaction.list', { filter: { state: ['offen'] }, per_page: 500 }).then((r) => (passend = (r as unknown as { rows: Umsatzzeile[] }).rows.filter((u) => u.matches).length), () => {})
  }
  $effect(() => {
    // Back from the Abgleich: the list shows what changed there.
    if (!s[2])
      untrack(() => {
        reload++
        zaehlePassende()
        zaehleOffene()
      })
  })
  async function allePassenden() {
    error = null
    try {
      const r = await command('bank_transaction.assign_matching', {})
      toast(t('zahlungen.passende.ok', { n: r.count }))
      zaehlen()
      reload++
      zaehlePassende()
      zaehleOffene()
    } catch (e) {
      error = e
    }
  }
  const offen_ = (id: string) => href(`/ausgaben/zahlungen/${id}`, route.query)
  const schliessen = $derived(zurueck('/ausgaben/zahlungen'))
</script>

<div class="zahlungen">
  {#if offene}
    <div class="naechster attn" role="group" aria-label={t('naechster.label')} data-testid="offene">
      <p><span class="label">{t('naechster.label')}</span> {t(offene === 1 ? 'zahlungen.offene.eins' : 'zahlungen.offene', { n: offene })}{#if passend}<br /><span class="quiet small">{t('zahlungen.passende', { n: passend })}</span>{/if}</p>
      <span class="actions left">
        {#if passend}<button type="button" class="btn" onclick={allePassenden}>{t('zahlungen.passende.aktion')}</button>{/if}
        {#if aelteste}<a class="btn" href={offen_(aelteste)}>{t('zahlungen.abgleichen')}</a>{/if}
      </span>
    </div>
  {:else if !konten.length && !startbar()}
    <Naechster text={t('zahlungen.ohne_konto')} action={t('bank.anlegen')} href="#/konto/automatisierung/schnittstellen/bankkonto" />
  {/if}
  <!-- #42: the Bankzugang with its status, or "Bank verbinden" while none is connected -->
  <Bankzugaenge kompakt leer={kontenDa && !konten.length} geaendert={() => (reload++, zaehleOffene(), zaehlePassende())} />
  <Refusal {error} />
  <Table label={t('zahlungen.titel')} columns={cols} liste="bank_transaction.list" csv="zahlungen.csv" {reload} gruppe={(u) => (u.eintrag ? { key: `${u.delivery_id}|${u.eintrag.bank_reference ?? ''}|${u.posting_date}`, text: t('zahlungen.eintrag', { ref: u.eintrag.bank_reference ?? '', betrag: geld(u.eintrag.amount), datum: datum(u.posting_date) }) } : null)}>
    {#snippet cell(u, c)}
      {#if c.key === 'name'}<a href={offen_(u.bank_transaction_id)}>{c.value(u)}</a>{#if u.name}<br /><span class="quiet small">{u.remittance_info}</span>{/if}
      {:else if c.key === 'amount'}<span class="betrag">{c.value(u)}</span>
      {:else if c.key === 'state'}<span class="status" class:attn={u.state !== 'zugeordnet'}>{c.value(u)}{u.state === 'offen' && u.matches ? ` · ${t('umsatz.passt')}` : ''}</span>
      {:else}<Glosse text={c.value(u)} />{/if}
    {/snippet}
    {#snippet foot(p)}
      {@const r = p.roh as Umsatzsummen}
      <tr class="summe"><td colspan="3">{t('zahlungen.summe.eingang', { n: p.gefiltert })}</td><td class="betrag" data-testid="summe-eingang">{geld(r.total_incoming)}</td></tr>
      <tr class="summe"><td colspan="3">{t('zahlungen.summe.ausgang')}</td><td class="betrag" data-testid="summe-ausgang">{geld(r.total_outgoing)}</td></tr>
      <tr class="summe"><td colspan="3">{t('zahlungen.summe.offen')}</td><td class="betrag" data-testid="summe-offen">{geld(r.total_open)}</td></tr>
    {/snippet}
  </Table>
  <p class="quiet small">{t(startbar() ? 'bzg.wege' : 'zahlungen.wege')} <a href={dorthin('/eingang/import')}>{t('import.titel')}</a> · <a href="#/konto/automatisierung/schnittstellen/bankkonto">{t('bank.titel')}</a></p>
</div>

{#if s[2]}
  {#key s[2]}<Abgleich umsatzId={s[2]} close={schliessen} trail={[[t('nav.ausgaben'), '#/ausgaben'], [t('zahlungen.titel'), schliessen]]} />{/key}
{/if}
