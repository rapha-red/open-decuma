<script lang="ts">
  // "Rechnungseingang bestätigen" (#141): Belege whose invoice date and Eingang in Decuma lie in
  // different periods and which the setting "Rechnungen liegen mir in der Regel am Rechnungsdatum
  // vor" does not decide (off, period filed, two years; the reason beside the date), each with the
  // invoice date as the proposal, grouped by the period that
  // results. One button confirms the whole list as shown (`invoice_receipt.confirm`); "Tag ändern"
  // confirms one Beleg with another day and names the period that results. Nothing is set without
  // that. Shown only when there is something to confirm.
  import { command, query, type Schemas } from './api'
  import { t, datum } from './i18n.svelte'
  import { toast } from './toast.svelte'
  import Refusal from './Refusal.svelte'
  import { zeitraumName } from './lohn'

  type B = Schemas['Offener']
  let { geaendert, reload = 0 }: { geaendert?: () => void; reload?: number } = $props()
  let belege = $state<B[]>([])
  let error = $state<unknown>(null)
  let busy = $state(false)
  // The Beleg whose day is being changed, with the days typed.
  let offen = $state<string | null>(null)
  // Collapsed to one line until the person opens it; the batch confirmation exists only open, where
  // every Beleg shows with its period (kb rule Nr. 2).
  let auf = $state(false)
  let erhalten = $state('')
  let leistung = $state('')
  const laden = () => query('invoice_receipt.pending', {}).then((r) => (belege = r.belege), (e) => (error = e))
  $effect(() => {
    void reload
    laden()
  })
  const perioden = $derived([...new Set(belege.map((b) => b.period))].sort())
  // Every row asks the day of receipt: the plain sentence; else the one that also names the day of the supply.
  const nurEingang = $derived(belege.every((b) => b.receipt_asked))

  async function senden(liste: Schemas['Besitz'][]) {
    busy = true
    error = null
    try {
      const r = await command('invoice_receipt.confirm', { belege: liste })
      const kopf = r.belege.length === 1 ? t('besitz.bestaetigt.einer', { zeitraum: zeitraumName(r.belege[0].period) }) : t('besitz.bestaetigt')
      toast([kopf, ...new Set(r.belege.map((b) => b.next_step ?? ''))].join(' ').trim())
      offen = null
      await laden()
      geaendert?.()
    } catch (e) {
      error = e
    } finally {
      busy = false
    }
  }
  // What else the day stands for: the day of the supply of a Beleg that names none, the day of a card payment.
  const auch = (b: B) => {
    const was = [b.supply_date_proposal ? t('besitz.leistung') : '', b.card_payment_day ? t('besitz.karte') : ''].filter(Boolean).join(', ')
    return was && `(${b.receipt_asked ? t('besitz.auch', { was }) : was})`
  }
  // Why the setting does not decide this Beleg where the card does not say it already (off: the
  // card's sentence; a transmitted period: the note of its group).
  const grund = (b: B) => (b.asked_because === 'two_calendar_years' ? t('besitz.grund.two_calendar_years') : '')
  const alle = () => senden(belege.map((b) => ({ beleg_id: b.beleg_id, rechnung_erhalten_am: b.receipt_asked ? b.proposal : undefined, supply_date: b.supply_date_proposal ?? undefined })))
  const einer = (b: B) => senden([{ beleg_id: b.beleg_id, rechnung_erhalten_am: b.receipt_asked ? erhalten : undefined, supply_date: b.supply_date_proposal ? leistung : undefined }])
  function aendern(b: B) {
    error = null
    offen = offen === b.beleg_id ? null : b.beleg_id
    erhalten = b.proposal
    leistung = b.supply_date_proposal ?? ''
  }
</script>

{#if belege.length}
  <section class="naechster" class:besitz={auf} aria-labelledby="besitz-titel" data-testid="rechnungsbesitz">
    {#if !auf}
      <div class="kurz">
        <h2 id="besitz-titel">{t('besitz.titel')}</h2>
        <p>{t(nurEingang ? 'besitz.kurz' : 'besitz.kurz.tag', { n: belege.length })}</p>
        <p class="quiet small">{perioden.map((p) => `${zeitraumName(p)}: ${belege.filter((b) => b.period === p).length}`).join(' · ')}</p>
      </div>
      <button type="button" class="btn primary" aria-expanded="false" onclick={() => (auf = true)}>{t('besitz.ansehen')}</button>
    {:else}
      <h2 id="besitz-titel">{t('besitz.titel')}</h2>
      <p class="quiet">{t(nurEingang ? 'besitz.zeile' : 'besitz.zeile.tag', { n: belege.length })}</p>
      {#each perioden as p (p)}
        {@const zeilen = belege.filter((b) => b.period === p).sort((a, b) => a.proposal.localeCompare(b.proposal))}
        <h3>{zeitraumName(p)} <span class="quiet">· {t('besitz.anzahl', { n: zeilen.length })}</span></h3>
        {#each new Set(zeilen.map((b) => b.next_step).filter(Boolean)) as s (s)}<p class="small schritt">{s}</p>{/each}
        <ul>
          {#each zeilen as b (b.beleg_id)}
            <li>
              <span class="wer">{b.issuer ?? t('besitz.ohne_aussteller')}{#if b.rechnungsnummer}<span class="quiet small">{b.rechnungsnummer}</span>{/if}</span>
              <span class="tag">{datum(b.proposal)}{#if grund(b)}<span class="quiet small">{grund(b)}</span>{/if}{#if auch(b)}<span class="quiet small">{auch(b)}</span>{/if}</span>
              <button type="button" class="link-btn small" aria-expanded={offen === b.beleg_id} onclick={() => aendern(b)}>{t('besitz.aendern')}<span class="sr"> {b.issuer ?? ''} {b.rechnungsnummer ?? ''}</span></button>
              {#if offen === b.beleg_id}
                <form class="aendern" onsubmit={(e) => (e.preventDefault(), einer(b))}>
                  {#if b.receipt_asked}
                    <label class="field">{t('besitz.erhalten_am')}<input type="date" required min={b.belegdatum} max={b.eingang} bind:value={erhalten} /></label>
                  {/if}
                  {#if b.supply_date_proposal}
                    <label class="field">{t('besitz.leistung')}<input type="date" required bind:value={leistung} /></label>
                  {/if}
                  <Refusal {error} />
                  <div class="actions left">
                    <button type="submit" class="btn" disabled={busy}>{t('besitz.einer')}</button>
                    <button type="button" class="link-btn" onclick={() => (offen = null)}>{t('besitz.abbrechen')}</button>
                  </div>
                </form>
              {/if}
            </li>
          {/each}
        </ul>
      {/each}
      {#if !offen}<Refusal {error} />{/if}
      <div class="actions left">
        <button type="button" class="btn primary" disabled={busy} onclick={alle}>{t('besitz.bestaetigen')}</button>
        <button type="button" class="link-btn" aria-expanded="true" onclick={() => ((auf = false), (offen = null))}>{t('besitz.zuklappen')}</button>
      </div>
    {/if}
  </section>
{/if}

<style>
  .besitz {
    display: block;
  }
  h2 {
    font-size: inherit;
    margin: 0 0 var(--s1);
  }
  .kurz {
    flex: 1 1 28ch;
    min-width: 0;
  }
  .kurz p {
    margin: 0;
  }
  .schritt {
    margin: var(--s1) 0 0;
  }
  ul {
    list-style: none;
    padding: 0;
    margin: var(--s1) 0 var(--s3);
  }
  li {
    display: grid;
    grid-template-columns: minmax(0, 1fr) auto auto;
    align-items: baseline;
    gap: 0 var(--s3);
    padding: 2px 0;
    border-top: var(--hairline);
  }
  .wer {
    display: flex;
    flex-wrap: wrap;
    align-items: baseline;
    gap: 0 var(--s2);
  }
  .tag {
    display: flex;
    flex-wrap: wrap;
    justify-content: flex-end;
    align-items: baseline;
    gap: 0 var(--s2);
    font-variant-numeric: tabular-nums;
  }
  .actions {
    align-items: center;
    gap: var(--s4);
  }
  .link-btn {
    min-height: 32px;
  }
  .aendern {
    grid-column: 1 / -1;
    display: flex;
    flex-wrap: wrap;
    align-items: flex-end;
    gap: var(--s2) var(--s3);
    padding: var(--s2) 0;
  }
  .aendern .field {
    margin: 0;
  }
  .aendern .actions {
    align-items: center;
  }
  @media (max-width: 760px) {
    .kurz {
      flex: none;
    }
    .tag {
      display: block;
      text-align: right;
    }
    .tag .quiet {
      display: block;
    }
  }
  h3 {
    font-size: var(--fs-sm);
    margin: var(--s4) 0 0;
  }
</style>
