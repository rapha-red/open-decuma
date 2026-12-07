<script lang="ts">
  // Konto > Automatisierung > Schnittstellen > Bankkonto > Doppelte Umsätze: the dry run of the one-off repair (ADR 0060,
  // `bank_transaction.list_duplicates`) for one Bankkonto, then `mark_duplicates` after a confirm.
  // Lines are marked, never removed; the list for the Inhaber and Verwalten, the mark for the Inhaber only (the server decides).
  import { command, query, Problem, type Schemas } from '../lib/api'
  import { t, datum } from '../lib/i18n.svelte'
  import { toast } from '../lib/toast.svelte'
  import Sheet from '../lib/Sheet.svelte'
  import Refusal from '../lib/Refusal.svelte'
  import Confirm from '../lib/Confirm.svelte'
  import { inhaber } from '../lib/app.svelte'

  let { id }: { id: string } = $props()
  const zurueck = '#/konto/automatisierung/schnittstellen/bankkonto'
  let liste = $state<Schemas['DuplicatesMarked'] | null>(null)
  let error = $state<unknown>(null)
  let frage = $state(false)
  /** What the run did, kept in the sheet (the toast sits behind it). */
  let ergebnis = $state('')
  /** The list changed since it was shown (409): read again, nothing marked. */
  let veraltet = $state<unknown>(null)
  const laden = () =>
    query('bank_transaction.list_duplicates', { bank_account_id: id }).then(
      (r) => (liste = r),
      (e) => (error = e),
    )
  laden()

  const rows = $derived(liste?.rows ?? [])
  /** Per source of the earlier line: how many lines repeat it and the days its deliveries arrived. */
  const quellen = $derived(
    (['file', 'api'] as const)
      .map((q) => {
        const r = rows.filter((x) => x.action === 'mark' && x.original_source === q)
        return { q, n: r.length, daten: [...new Set(r.map((x) => datum(x.original_received_on ?? x.original_posting_date)))].join(', ') }
      })
      .filter((x) => x.n),
  )
  const n = $derived(liste?.marked ?? 0)
  const m = $derived(liste?.held ?? 0)

  async function markieren() {
    ergebnis = ''
    veraltet = null
    try {
      // The digest of the list shown: the server marks only that list, never one changed since.
      const r = await command('bank_transaction.mark_duplicates', { bank_account_id: id, digest: liste!.digest })
      ergebnis = t('dedup.markiert', { n: r.marked, m: r.held })
      toast(ergebnis)
    } catch (e) {
      if (!(e instanceof Problem && e.status === 409)) throw e
      veraltet = e
    }
    await laden()
  }
</script>

<Sheet title={t('dedup.titel')} sub={t('dedup.sub')} close={zurueck} trail={[[t('konto.titel'), '#/konto/automatisierung'], [t('schnittstellen.tab.bankkonto'), zurueck]]}>
  {#if liste}
    {#if ergebnis}<p class="note" role="status">{ergebnis}</p>{/if}
    <Refusal error={veraltet} />
    <div data-testid="dedup-summe">
      {#each quellen as s (s.q)}<p>{t(s.q === 'file' ? 'dedup.datei' : 'dedup.abruf', { n: s.n, daten: s.daten })}</p>{/each}
      {#if m}<p>{t('dedup.unklar', { m })}</p>{/if}
      {#if !n && !m}<p class="quiet">{t('dedup.keine')}</p>{/if}
    </div>
    {#if rows.length}
      <ul class="rows">
        {#each rows as r (r.bank_transaction_id)}
          <li class="row static" data-testid="dedup-zeile" data-action={r.action}>
            <span>{datum(r.posting_date)} · {r.counterparty ?? t('dedup.ohne_name')}<br /><span class="small quiet">{t(r.original_source === 'file' ? 'dedup.wie.datei' : 'dedup.wie.abruf', { tag: datum(r.original_posting_date), am: datum(r.original_received_on ?? r.original_posting_date) })}</span></span>
            <span class="mark" class:attn={r.action === 'hold'}>{t(`dedup.aktion.${r.action}` as 'dedup.aktion.mark')}</span>
          </li>
        {/each}
      </ul>
    {/if}
  {/if}
  {#if (n || m) && !inhaber()}<p class="note">{t('dedup.nur_inhaber')}</p>{/if}
  <Refusal {error} />

  {#snippet foot()}
    <a class="btn" href={zurueck}>{t(n || m ? 'aktion.abbrechen' : 'aktion.fertig')}</a>
    {#if (n || m) && inhaber()}<button type="button" class="btn primary" onclick={() => (frage = true)}>{t('dedup.markieren', { n })}</button>{/if}
  {/snippet}
</Sheet>

<Confirm bind:open={frage} title={t('dedup.frage', { n })} action={t('dedup.markieren', { n })} onconfirm={markieren}>
  <p>{t('dedup.folge')}</p>
</Confirm>

<style>
  /* the line and what happens to it; no third column as in other lists */
  .row {
    grid-template-columns: minmax(0, 1fr) auto;
  }
</style>
