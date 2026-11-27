<script lang="ts">
  import Glosse from './Glosse.svelte'
  // The Rückfrage before the first Voranmeldung: does the company belong to an Organkreis? It stands
  // above everything else and blocks the Freigabe until answered. "Nein" is recorded once; "Ja" asks
  // from which day (and until which, if it ended), then gets one calm sentence; a period that
  // straddles the dates says so. "Antwort ändern" reopens the question.
  import { t } from './i18n.svelte'
  import { tip } from './tip'
  import { toast } from './toast.svelte'
  import type { Key } from './strings'
  import { ausfuehren, type Meldung } from './steuern'
  import Refusal from './Refusal.svelte'

  let { m, neu }: { m: Meldung; neu: () => void } = $props()
  let error = $state<unknown>(null)
  /** "Antwort ändern" reopens the question here; the answer chosen then is recorded. */
  let nochmal = $state(false)
  /** "Ja" opens the dates of the Organkreis. */
  let ja = $state(false)
  let ab = $state('')
  let bis = $state('')
  async function antworten(antwort: 'ja' | 'nein') {
    error = null
    try {
      await ausfuehren('organkreis.answer', antwort === 'ja' ? { answer: antwort, ab, ...(bis ? { bis } : {}) } : { answer: antwort })
      if (antwort === 'nein') toast(t('organ.nein.toast'))
      nochmal = false
      ja = false
      neu()
    } catch (e) {
      error = e
    }
  }
  const vz = $derived(m.voranmeldungszeitraum ? t(`meldung.vz.${m.period.kind}` as Key) : '')
  const art = $derived(m.besteuerungsart ? t(`wert.besteuerung.${m.besteuerungsart}` as Key) : '')
</script>

{#if m.organkreis === 'offen' || nochmal}
  <section class="note attn organ" aria-labelledby="organ-frage">
    <p class="status attn"><span class="term" use:tip={t('organ.tip')}>{t('organ.rueckfrage')}</span></p>
    <p id="organ-frage"><strong>{t('organ.frage')}</strong></p>
    <p class="quiet">{t('organ.zeile')} {t('organ.bestaetigen', { vz, art })}</p>
    {#if ja}
      <form class="organ-daten" onsubmit={(e) => { e.preventDefault(); antworten('ja') }}>
        <label class="field"><span>{t('organ.ab')}</span><input type="date" bind:value={ab} required /></label>
        <label class="field"><span>{t('organ.bis')}</span><input type="date" bind:value={bis} min={ab || undefined} /></label>
        <div class="actions left"><button type="submit" class="btn">{t('organ.ja.speichern')}</button></div>
      </form>
    {:else}
      <div class="actions left">
        <button type="button" class="btn" onclick={() => antworten('nein')}>{t('organ.nein')}</button>
        <button type="button" class="btn" onclick={() => (ja = true)}>{t('organ.ja')}</button>
      </div>
    {/if}
    <Refusal {error} />
  </section>
{:else if m.organkreis === 'wechsel'}
  <section class="note attn organ" aria-labelledby="organ-wechsel">
    <p id="organ-wechsel" class="status attn"><Glosse text={t('organ.rueckfrage')} /></p>
    <p>{m.release_missing?.text} <button type="button" class="link-btn" onclick={() => (nochmal = true)}>{t('organ.aendern')}</button></p>
  </section>
{:else if m.organkreis === 'ja'}
  <section class="note organ" aria-labelledby="organ-ja">
    <p id="organ-ja" class="status"><span class="term" use:tip={t('zustand.entfaellt.tip')}>{t('organ.entfaellt')}</span></p>
    <p>{t('organ.ja.satz')} <button type="button" class="link-btn" onclick={() => (nochmal = true)}>{t('organ.aendern')}</button></p>
    <Refusal {error} />
  </section>
{/if}

<style>
  .organ {
    display: grid;
    gap: var(--s2);
    margin-bottom: var(--s5);
  }
  .organ p {
    margin: 0;
  }
  .organ-daten {
    display: grid;
    gap: var(--s2);
  }
</style>
