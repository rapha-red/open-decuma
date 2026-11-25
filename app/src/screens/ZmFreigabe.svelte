<script lang="ts">
  // The Freigabe of a Zusammenfassende Meldung inside the shared Freigabe screen: the lines with the
  // hash, "Ich habe die Werte geprüft", the way "Von Hand in Mein ELSTER" (no upload file while its
  // layout is not confirmed); the Freigabe is a critical Command (second factor, the shared
  // step-up). Then the input sheet, one row per USt-IdNr. and kind with "Kopieren", the
  // Transferticket and the state after filing.
  import { command, query, type Schemas } from '../lib/api'
  import { t, datum } from '../lib/i18n.svelte'
  import { geld } from '../lib/buch'
  import { toast } from '../lib/toast.svelte'
  import { zmLesen, type Zm } from '../lib/steuern'
  import type { Key } from '../lib/strings'
  import Crumbs from '../lib/Crumbs.svelte'
  import Naechster from '../lib/Naechster.svelte'
  import Refusal from '../lib/Refusal.svelte'
  import Warnungen from '../lib/Warnungen.svelte'

  let { meldung, druck = false }: { meldung: string; druck?: boolean } = $props()
  const zurueck = $derived(`#/steuern/${meldung}`)
  let z = $state<Zm | null>(null)
  let blatt = $state<Schemas['ZmEingabeblatt'] | null>(null)
  let error = $state<unknown>(null)
  let warnungen = $state<{ code: string; text: string }[]>([])
  async function laden() {
    try {
      const x = await zmLesen(meldung)
      blatt = x.zustand === 'freigegeben' || druck ? await query('zusammenfassende_meldung.eingabeblatt', { meldung: x.meldung }).catch(() => null) : null
      z = x
    } catch (e) {
      error = e
    }
  }
  laden()

  let geprueft = $state(false)
  let busy = $state(false)
  const hash = $derived(z ? z.stand_hash.slice(0, 12).replace(/(.{4})(?=.)/g, '$1 ') : '')
  const fehlt = $derived(z?.freigabe_fehlt?.text ?? (geprueft ? null : t('fr.fehlt.geprueft')))
  async function freigeben() {
    if (!z || fehlt) return
    busy = true
    error = null
    try {
      const r = await command('zusammenfassende_meldung.freigeben', { meldung: z.meldung, hash: z.stand_hash, geprueft: true })
      warnungen = r.warnungen ?? []
      await command('zusammenfassende_meldung.uebermitteln', { meldung: z.meldung })
      await laden()
    } catch (x) {
      error = x
      await laden()
    } finally {
      busy = false
    }
  }
  let ticket = $state('')
  async function vermerken(ev: SubmitEvent) {
    ev.preventDefault()
    if (!z) return
    busy = true
    error = null
    try {
      await command('zusammenfassende_meldung.als_uebermittelt_vermerken', { meldung: z.meldung, transferticket: ticket.trim() })
      toast(t('fertig.titel'))
      await laden()
    } catch (x) {
      error = x
    } finally {
      busy = false
    }
  }
  async function kopieren(w: string) {
    try {
      await navigator.clipboard.writeText(w)
      toast(t('toast.kopiert'))
    } catch {
      /* no clipboard: the value stays readable */
    }
  }
  const letzte = $derived(z?.uebermittelt.at(-1) ?? null)
  const zeilen = $derived(z ? (z.version > 1 ? z.meldezeilen : z.zeilen.map((l) => ({ ust_idnr: l.ust_idnr, art: l.art, betrag: l.betrag }))) : [])
</script>

{#snippet eingabeblatt(b: Schemas['ZmEingabeblatt'])}
  <dl class="facts">
    <div class="fact"><dt>{t('zm.ust_idnr')}</dt><dd class="mono">{b.ust_idnr ?? ''}</dd></div>
    <div class="fact"><dt>{t('hand.zeitraum')}</dt><dd class="mono">{b.zeitraum}</dd></div>
  </dl>
  <ol class="blatt" data-testid="eingabeblatt">
    {#each b.zeilen as l, i (i)}
      <li>
        <span class="mono">{l.ust_idnr}</span>
        <span>{t(`zm.art.${l.art}` as Key)} <span class="mono quiet">{l.art}</span></span>
        <span class="num mono">{l.betrag}</span>
        {#if !druck}<button type="button" class="btn" onclick={() => kopieren(`${l.ust_idnr};${l.betrag};${l.art}`)} aria-label={t('hand.kopieren.wert', { wert: l.ust_idnr })}>{t('hand.kopieren')}</button>{/if}
      </li>
    {/each}
  </ol>
{/snippet}

<div class="frame">
  {#if !druck}<header class="top"><Crumbs trail={[[t('nav.steuern'), '#/steuern/meldungen'], [z?.bezeichnung ?? meldung, zurueck]]} current={t('fr.titel')} /></header>{/if}
  <main class="col">
    <Refusal {error} />
    {#if druck && blatt}
      <h1>{z?.bezeichnung}</h1>
      {@render eingabeblatt(blatt)}
    {:else if z && z.zustand === 'uebermittelt'}
      <h1>{t('fertig.titel')}</h1>
      <dl class="facts">
        {#if letzte}
          <div class="fact"><dt>{t('fertig.ticket')}</dt><dd class="mono" data-testid="transferticket">{letzte.transferticket}</dd></div>
          <div class="fact"><dt>{t('fertig.wann')}</dt><dd>{letzte.uebermittelt_am ? datum(letzte.uebermittelt_am) : ''}</dd></div>
        {/if}
        <div class="fact"><dt>{t('fertig.weg')}</dt><dd>{t('fr.weg.von_hand')}</dd></div>
      </dl>
      <Naechster text={z.naechster_schritt.text} action={t('zm.zurueck')} href={zurueck} />
    {:else if z && z.zustand === 'freigegeben' && blatt}
      <h1>{t('hand.titel')}</h1>
      <Warnungen {warnungen} />
      <Naechster text={t('hand.naechster')} attn />
      {#if blatt.veraltet}<p class="note attn">{t('fr.veraltet')}</p>{/if}
      <section>
        <h2 class="label"><span>{t('hand.blatt')}</span><a class="link-btn" href={`#/steuern/${z.meldung}/freigabe/druck`}>{t('hand.druck')}</a></h2>
        {@render eingabeblatt(blatt)}
      </section>
      <form class="ticket" onsubmit={vermerken}>
        <label class="field" for="zm-ticket"><span>{t('hand.ticket')}</span><input id="zm-ticket" class="mono" bind:value={ticket} autocomplete="off" required /></label>
        <button class="btn primary large" disabled={busy || !ticket.trim()}>{t('hand.vermerken')}</button>
      </form>
    {:else if z}
      <div class="head">
        <h1>{t(z.zustand === 'berichtigung_noetig' ? 'fr.titel.again' : 'fr.titel')}</h1>
        <p class="quiet">{z.bezeichnung}</p>
      </div>
      {#if z.freigabe?.zustand === 'verfallen'}<p class="note attn">{t('fr.veraltet')}</p>{/if}
      <section>
        <h2 class="label"><span>{t('fr.werte')}</span><span class="mono quiet" data-testid="hash">{t('fr.hash', { hash })}</span></h2>
        <ul class="vals">
          {#each zeilen as l (l.ust_idnr + l.art)}<li><span><span class="mono">{l.ust_idnr}</span> · {t(`zm.art.${l.art}` as Key)}</span><span class="num">{geld(l.betrag)}</span></li>{/each}
          <li class="summe"><span>{t('zm.sum')}</span><span class="num">{geld(z.summe)}</span></li>
        </ul>
      </section>
      <fieldset class="wege">
        <legend class="label">{t('fr.weg')}</legend>
        <label class="opt on"><input type="radio" name="weg" checked /> <strong>{t('fr.weg.von_hand')}</strong></label>
      </fieldset>
      <label class="check big"><input type="checkbox" bind:checked={geprueft} disabled={!!z.freigabe_fehlt} /> <span>{t('fr.geprueft')}</span></label>
      <div class="knopf">
        <button type="button" class="btn primary large" disabled={!!fehlt || busy} onclick={freigeben}>{t('fr.knopf')}</button>
        <p class="quiet" aria-live="polite" data-testid="fehlt">{fehlt ?? t('fr.danach')}</p>
      </div>
    {/if}
  </main>
</div>

<style>
  .top {
    padding: var(--s4) clamp(var(--s4), 5vw, var(--s7));
    border-bottom: var(--hairline);
  }
  .col {
    max-width: 880px;
    margin: 0 auto;
    padding: var(--s6) clamp(var(--s4), 5vw, var(--s7)) var(--s8);
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    gap: var(--s5);
  }
  h1,
  .head p {
    margin: 0;
  }
  .label {
    display: flex;
    flex-wrap: wrap;
    justify-content: space-between;
    gap: var(--s2) var(--s4);
    margin: 0 0 var(--s2);
    padding-bottom: var(--s2);
    border-bottom: var(--hairline);
    font-size: var(--fs-md);
  }
  .vals,
  .blatt {
    list-style: none;
    margin: 0;
    padding: 0;
  }
  .vals li,
  .blatt li {
    display: grid;
    grid-template-columns: minmax(0, 1fr) auto;
    gap: var(--s1) var(--s4);
    padding: var(--s2) 0;
    border-bottom: var(--hairline);
  }
  .vals .summe {
    font-weight: var(--fw-semibold);
  }
  .blatt li {
    grid-template-columns: 12em minmax(0, 1fr) auto auto;
    align-items: center;
  }
  .ticket {
    display: grid;
    gap: var(--s3);
  }
  fieldset {
    border: 0;
    margin: 0;
    padding: 0;
  }
  .knopf p {
    margin: var(--s2) 0 0;
  }
  @media (max-width: 760px) {
    .blatt li {
      grid-template-columns: minmax(0, 1fr) auto;
    }
  }
</style>
