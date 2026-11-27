<script lang="ts">
  // "Rechnungseingang bestätigen" (#141): Belege whose invoice date and Eingang in Decuma lie in
  // different months, each with the invoice date as the proposal and the period that results. The
  // person ticks what is true and confirms once (`invoice_receipt.confirm`); nothing is set
  // without that. Shown only when there is something to confirm.
  import { command, query, type Schemas } from './api'
  import { t, datum } from './i18n.svelte'
  import { toast } from './toast.svelte'
  import Refusal from './Refusal.svelte'
  import { zeitraumName } from './lohn'

  let { geaendert, reload = 0 }: { geaendert?: () => void; reload?: number } = $props()
  let belege = $state<Schemas['Offener'][]>([])
  const wahl = $state<Record<string, boolean>>({})
  let error = $state<unknown>(null)
  let busy = $state(false)
  const laden = () => query('invoice_receipt.pending', {}).then((r) => (belege = r.belege), (e) => (error = e))
  $effect(() => {
    void reload
    laden()
  })

  async function bestaetigen() {
    busy = true
    error = null
    try {
      const r = await command('invoice_receipt.confirm', {
        belege: belege.filter((b) => wahl[b.beleg_id]).map((b) => ({ beleg_id: b.beleg_id, rechnung_erhalten_am: b.receipt_asked ? b.proposal : undefined, supply_date: b.supply_date_proposal ?? undefined })),
      })
      toast([t('besitz.bestaetigt'), ...r.belege.map((b) => b.next_step ?? '')].join(' ').trim())
      await laden()
      geaendert?.()
    } catch (e) {
      error = e
    } finally {
      busy = false
    }
  }
</script>

{#if belege.length}
  <section class="naechster" aria-labelledby="besitz-titel" data-testid="rechnungsbesitz">
    <h2 id="besitz-titel">{t('besitz.titel')}</h2>
    <p class="quiet">{t('besitz.zeile')}</p>
    <ul class="plain">
      {#each belege as b (b.beleg_id)}
        <li>
          <label class="check">
            <input type="checkbox" bind:checked={wahl[b.beleg_id]} />
            <span>
              {[b.aussteller, b.rechnungsnummer].filter(Boolean).join(' · ')} · {[b.receipt_asked ? t('besitz.eingang') : '', b.supply_date_proposal ? t('besitz.leistung') : '', b.card_payment_day ? t('besitz.karte') : ''].filter(Boolean).join(', ')} {datum(b.proposal)} · {t('besitz.zeitraum')} {zeitraumName(b.period)}
              {#if b.next_step}<br /><span class="quiet small">{b.next_step}</span>{/if}
            </span>
          </label>
        </li>
      {/each}
    </ul>
    <Refusal {error} />
    <div class="actions left"><button type="button" class="btn" disabled={busy || !belege.some((b) => wahl[b.beleg_id])} onclick={bestaetigen}>{t('besitz.bestaetigen')}</button></div>
  </section>
{/if}
