<script lang="ts">
  // "Automatisch buchen ab Konfidenz" (ADR 0062): the switch, the threshold per question kind with
  // the calibration the decision port's provider measured beside it, and the amount limit per Beleg
  // (the one of delegated decisions). Only the Inhaber changes them; the second factor is asked by api.ts.
  import { command, query, type Schemas } from '../lib/api'
  import { t, datum } from '../lib/i18n.svelte'
  import { inhaber } from '../lib/app.svelte'
  import type { Key } from '../lib/strings'
  import { toast } from '../lib/toast.svelte'
  import Refusal from '../lib/Refusal.svelte'

  let s = $state<Schemas['AutoBooking'] | null>(null)
  let d = $state<Schemas['DelegationSettings'] | null>(null)
  let an = $state(false)
  let standard = $state('')
  let je = $state<Record<string, string>>({})
  let grenze = $state('')
  let error = $state<unknown>(null)
  let busy = $state(false)
  const pct = (x: number | null | undefined) => (x == null ? '' : String(Math.round(x * 1000) / 10))
  const score = (v: string) => (v.trim() === '' ? null : Number(v.replace(',', '.')) / 100)

  function zeigen(x: Schemas['AutoBooking']) {
    s = x
    an = x.enabled
    standard = pct(x.default_threshold)
    je = Object.fromEntries(x.kinds.map((k) => [k.kind, pct(x.thresholds[k.kind])]))
    grenze = x.amount_limit == null ? '' : String(x.amount_limit)
  }
  const laden = () =>
    Promise.all([query('auto_booking.get', {}), query('delegation.get', {})]).then(([a, b]) => {
      d = b
      zeigen(a)
    }, (e) => (error = e))
  laden()

  async function speichern(e: SubmitEvent) {
    e.preventDefault()
    if (!s || !d) return
    error = null
    busy = true
    try {
      const thresholds: Record<string, number> = {}
      for (const [k, v] of Object.entries(je)) {
        const x = score(v)
        if (x != null) thresholds[k] = x
      }
      const limit = grenze.trim() === '' ? null : grenze.trim().replace(',', '.')
      if (limit !== (s.amount_limit == null ? null : String(s.amount_limit))) {
        await command('delegation.set_major_decisions', { amount_limit: limit, correction_keeps_release: d.correction_keeps_release })
      }
      await command('auto_booking.set', { enabled: an, default_threshold: score(standard), thresholds })
      toast(t('auto.gespeichert'))
      await laden()
    } catch (x) {
      error = x
    }
    busy = false
  }
</script>

{#if s}
  <section class="auto" data-testid="auto-booking">
    <h2 class="section-title">{t('auto.titel')}</h2>
    <p class="quiet">{t('auto.text')}</p>
    <Refusal {error} />
    <form onsubmit={speichern}>
      <fieldset disabled={!inhaber() || busy}>
        <label class="switch"><input type="checkbox" role="switch" bind:checked={an} /><span>{t('auto.an')}</span></label>
        {#each s.kinds as k (k.kind)}
          <label class="field">
            <span>{t(`auto.kind.${k.kind}` as Key)}: {t('auto.schwelle')}</span>
            <input inputmode="decimal" autocomplete="off" bind:value={je[k.kind]} placeholder={k.calibration && k.precision_first ? `${pct(k.calibration.threshold)} (${t('auto.kalibriert')})` : ''} />
          </label>
          <p class="quiet small">
            {#if k.calibration}
              {t('auto.gemessen', { s: pct(k.calibration.threshold), p: pct(k.calibration.precision), w: pct(k.calibration.wilson_lower), n: k.calibration.cases, v: k.calibration.version })}
              {#if !k.precision_first}{' '}{t('auto.unter')}{/if}
            {:else}{t('auto.ohne')}{/if}
          </p>
        {/each}
        <label class="field"><span>{t('auto.standard')}</span><input inputmode="decimal" autocomplete="off" bind:value={standard} placeholder={t('auto.kalibriert')} /></label>
        <label class="field"><span>{t('auto.grenze')}</span><input inputmode="decimal" bind:value={grenze} autocomplete="off" /></label>
      </fieldset>
      {#if inhaber()}
        <p class="actions left"><button class="btn primary" type="submit" disabled={busy}>{t('auto.speichern')}</button></p>
      {:else}
        <p class="quiet small">{t('auto.nur_inhaber')}</p>
      {/if}
    </form>
    {#if s.changed_at}<p class="quiet small">{t('auto.geaendert', { tag: datum(s.changed_at, true) })}</p>{/if}
  </section>
{/if}

<style>
  .auto {
    margin-top: var(--s6);
  }
  fieldset {
    border: 0;
    padding: 0;
    margin: 0;
    display: grid;
    gap: var(--s3);
    max-width: 36rem;
  }
  .small {
    font-size: var(--text-sm, 0.875rem);
    margin: 0;
  }
</style>
