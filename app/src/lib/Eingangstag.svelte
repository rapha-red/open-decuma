<script lang="ts">
  // The day the invoice reached the person, where the setting "Rechnungen liegen mir in der Regel am
  // Rechnungsdatum vor" or an answer decided it (kb belegfunktion-und-aufbewahrung.md, Nummer 7), with
  // the period of its Vorsteuer and "Tag ändern". A booked Beleg changes by a Korrektur
  // (beleg_data.correct: Storno and new Buchung); the earlier day stays visible.
  import { command } from './api'
  import type { Beleg } from './buch'
  import { t, datum } from './i18n.svelte'
  import { toast } from './toast.svelte'
  import Refusal from './Refusal.svelte'
  import { zeitraumName } from './lohn'

  let { beleg, geaendert }: { beleg: Beleg; geaendert?: () => void } = $props()
  const r = $derived(beleg.receipt_day!)
  let offen = $state(false)
  let tag = $state('')
  let busy = $state(false)
  let error = $state<unknown>(null)
  async function speichern() {
    busy = true
    error = null
    try {
      if (beleg.buchungen.length) await command('beleg_data.correct', { beleg_id: beleg.beleg_id, belegdaten: { rechnung_erhalten_am: tag }, korrektur_buchen: true })
      else await command('invoice_receipt.confirm', { belege: [{ beleg_id: beleg.beleg_id, rechnung_erhalten_am: tag }] })
      offen = false
      toast(t('toast.gespeichert'))
      geaendert?.()
    } catch (e) {
      error = e
    } finally {
      busy = false
    }
  }
</script>

<p class="eingangstag" data-testid="eingangstag">
  <span>{t('besitz.tag')}: {r.by_setting ? t('besitz.tag.einstellung') : datum(r.day)}</span>
  {#if r.earlier}<span class="quiet">{t('besitz.tag.vorher', { tag: datum(r.earlier) })}</span>{/if}
  <span>· {t('besitz.tag.zeitraum', { zeitraum: zeitraumName(r.period) })}</span>
  <button type="button" class="link-btn small" aria-expanded={offen} onclick={() => ((offen = !offen), (tag = r.day))}>{t('besitz.aendern')}</button>
</p>
{#if offen}
  <form class="aendern" onsubmit={(e) => (e.preventDefault(), speichern())}>
    <label class="field">{t('besitz.erhalten_am')}<input type="date" required min={beleg.belegdaten?.felder.belegdatum?.wert} max={beleg.eingang_am.slice(0, 10)} bind:value={tag} /></label>
    <Refusal {error} />
    <div class="actions left">
      <button type="submit" class="btn" disabled={busy}>{t('besitz.einer')}</button>
      <button type="button" class="link-btn" onclick={() => (offen = false)}>{t('besitz.abbrechen')}</button>
    </div>
  </form>
{/if}

<style>
  .eingangstag {
    display: flex;
    flex-wrap: wrap;
    align-items: baseline;
    gap: 0 var(--s2);
  }
  .aendern {
    display: flex;
    flex-wrap: wrap;
    align-items: flex-end;
    gap: var(--s2) var(--s3);
  }
  .aendern .field {
    margin: 0;
  }
</style>
