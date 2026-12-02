<script lang="ts">
  // An advance received as a Kleinunternehmer whose period a person states (kleinunternehmer.set_advance_period),
  // without a proposal; one of a period under § 19 UStG is declared by hand and confirmed.
  import { command, type Schemas } from './api'
  import { t, datum } from './i18n.svelte'
  import { geld } from './buch'
  import Refusal from './Refusal.svelte'

  let { a, fertig }: { a: Schemas['KuAdvance']; fertig: () => void } = $props()
  let busy = $state(false)
  let error = $state<unknown>(null)
  async function set(counts: Schemas['KuAdvanceCounts'], declared = false) {
    busy = true
    error = null
    try {
      await command('kleinunternehmer.set_advance_period', { payment_id: a.payment_id, counts, declared })
      fertig()
    } catch (e) {
      error = e
    } finally {
      busy = false
    }
  }
</script>

{#if a.answers.length}
  <div class="actions left" role="group" aria-label={t('ku.advance', { datum: datum(a.paid_on), betrag: geld(a.amount) })} data-testid="ku-advance">
    <span class="strong">{t('ku.advance', { datum: datum(a.paid_on), betrag: geld(a.amount) })}</span>
    {#if a.state === 'by_hand'}
      <span class="quiet">{t('ku.advance.by_hand', { netto: geld(a.net), steuer: geld(a.tax) })}</span>
      <button type="button" class="btn small" disabled={busy} onclick={() => set(a.counts!, true)}>{t('ku.advance.declared')}</button>
    {:else}
      {#each a.answers as c (c)}<button type="button" class="btn small" disabled={busy} onclick={() => set(c)}>{t(`ku.advance.${c}`)}</button>{/each}
    {/if}
  </div>
  <Refusal {error} />
{/if}
