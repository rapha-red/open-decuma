<script lang="ts">
  // The way `eric` after the Freigabe (flag `eric`, ADR 0055): test or live before the button, what
  // the last transmission answered (read again, so it outlives a reload), an attempt nobody knows the
  // end of, and the new Freigabe after one that was used.
  import { command, query, type Schemas } from './api'
  import { t, datum } from './i18n.svelte'
  import Refusal from './Refusal.svelte'

  let {
    meldung,
    befehl,
    wege,
    release,
    begonnen = false,
    veraltet = false,
    laden,
    erneut,
  }: {
    meldung: string
    befehl: 'filing.transmit' | 'zusammenfassende_meldung.transmit' | 'est.transmit'
    wege: Schemas['MeldungWeg'][]
    release?: { release_id: string } | null
    begonnen?: boolean
    veraltet?: boolean
    laden: () => Promise<void>
    erneut: () => void
  } = $props()

  let versuche = $state<Schemas['Attempt'][]>([])
  let error = $state<unknown>(null)
  let busy = $state(false)
  let nichtVonHand = $state(false)
  let ticket = $state('')
  const lesen = () => query('filing.attempts', { meldung }).then((r) => (versuche = r.attempts), (e) => (error = e))
  // Again with every load of the screen: the transmission right after a Freigabe ends after this mounts.
  $effect(() => {
    void release
    lesen()
  })

  const weg = $derived(wege.find((w) => w.weg === 'eric'))
  const unklar = $derived(versuche.find((a) => a.mode === 'live' && a.outcome === 'unknown'))
  const dieser = $derived(versuche.filter((a) => a.release_id === release?.release_id).at(-1))
  const benutzt = $derived(!!dieser && !['rejected', 'not_arrived'].includes(dieser.outcome))

  async function tun(fn: () => Promise<unknown>) {
    busy = true
    error = null
    try {
      await fn()
    } catch (e) {
      error = e
    } finally {
      busy = false
    }
    await laden()
  }
  const senden = () => tun(() => command(befehl, { meldung, weg: 'eric', not_filed_by_hand: nichtVonHand }))
  const klaeren = (arrived: boolean) => tun(() => command('filing.resolve_attempt', { meldung, attempt_id: unklar!.attempt_id, arrived, ...(arrived ? { transferticket: ticket.trim() } : {}) }))
</script>

{#if unklar}
  <section class="note attn" data-testid="eric-unklar">
    <p>{t('fr.eric.unklar')} {t('fr.eric.unklar.wann', { datum: datum(unklar.started_at, true) })}</p>
    {#if unklar.transferticket}<p>{t('fr.eric.unklar.ticket', { ticket: unklar.transferticket })}</p>{/if}
    <label class="field ticket"><span>{t('hand.ticket')}</span><input class="mono" bind:value={ticket} autocomplete="off" /></label>
    <div class="actions left">
      <button type="button" class="btn primary" disabled={busy || !ticket.trim()} onclick={() => klaeren(true)}>{t('fr.eric.angekommen')}</button>
      <button type="button" class="btn" disabled={busy || !!ticket.trim()} onclick={() => klaeren(false)}>{t('fr.eric.nicht')}</button>
    </div>
  </section>
{:else if weg && !veraltet}
  {#if dieser?.outcome === 'rejected'}<p class="note attn" role="status" data-testid="eric-antwort">{t('fr.eric.abgelehnt', { grund: dieser.reason ?? '' })}</p>{/if}
  {#if benutzt}
    <section class="note attn" data-testid="eric-benutzt">
      <p role="status" data-testid="eric-antwort">{dieser?.outcome === 'accepted' && dieser.mode === 'test' ? t('fr.eric.test', { ticket: dieser.transferticket ?? '' }) : t('fr.eric.benutzt')}</p>
      <div class="actions left"><button type="button" class="btn" disabled={busy} onclick={erneut}>{t('fr.eric.erneut')}</button></div>
    </section>
  {:else if weg.refusal}
    <p class="note attn" data-testid="eric-nicht-moeglich">{weg.refusal} <a href="#/konto/unternehmen/elster">{t('elster.titel')}</a></p>
  {:else}
    {#if weg.mode === 'test'}<p class="note attn" data-testid="eric-probe">{t('fr.eric.probe')}</p>{/if}
    {#if begonnen}<label class="check"><input type="checkbox" bind:checked={nichtVonHand} /> <span>{t('fr.eric.nicht_von_hand')}</span></label>{/if}
    <div class="actions left"><button type="button" class="btn primary large" disabled={busy || (begonnen && !nichtVonHand)} onclick={senden}>{t(weg.mode === 'test' ? 'fr.eric.senden.probe' : 'fr.eric.senden')}</button></div>
  {/if}
{/if}
<Refusal {error} />

<style>
  .ticket {
    max-width: 360px;
  }
</style>
