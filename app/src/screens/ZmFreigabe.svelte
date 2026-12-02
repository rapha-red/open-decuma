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
  import Absender from '../lib/Absender.svelte'
  import ElsterWeg from '../lib/ElsterWeg.svelte'
  import { flag } from '../lib/app.svelte'

  let { meldung, druck = false }: { meldung: string; druck?: boolean } = $props()
  const zurueck = $derived(`#/steuern/${meldung}`)
  let z = $state<Zm | null>(null)
  let blatt = $state<Schemas['ZmEingabeblatt'] | null>(null)
  let error = $state<unknown>(null)
  let warnungen = $state<{ code: string; text: string }[]>([])
  async function laden() {
    try {
      const x = await zmLesen(meldung)
      blatt = x.state === 'freigegeben' || druck ? await query('zusammenfassende_meldung.input_sheet', { meldung: x.meldung }).catch(() => null) : null
      z = x
    } catch (e) {
      error = e
    }
  }
  laden()

  let geprueft = $state(false)
  // Directly to ELSTER (flag eric), as on the Freigabe of a Voranmeldung.
  let weg = $state('von_hand')
  let wieder = $state(false)
  const probe = $derived(z?.wege.some((w) => w.weg === weg && w.mode === 'test') ?? false)
  let busy = $state(false)
  const hash = $derived(z ? z.stand_hash.slice(0, 12).replace(/(.{4})(?=.)/g, '$1 ') : '')
  const fehlt = $derived(z?.release_missing?.text ?? (geprueft ? null : t('fr.fehlt.geprueft')))
  async function freigeben() {
    if (!z || fehlt) return
    busy = true
    error = null
    try {
      const r = await command('zusammenfassende_meldung.release', { meldung: z.meldung, hash: z.stand_hash, checked: true })
      warnungen = r.warnings ?? []
      wieder = false
      await command('zusammenfassende_meldung.transmit', { meldung: z.meldung, weg })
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
      await command('zusammenfassende_meldung.mark_as_transmitted', { meldung: z.meldung, transferticket: ticket.trim() })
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
  const letzte = $derived(z?.transmitted.at(-1) ?? null)
  const zeilen = $derived(z ? (z.version > 1 ? z.meldezeilen : z.rows.map((l) => ({ ust_idnr: l.ust_idnr, kind: l.kind, amount: l.amount }))) : [])
</script>

{#snippet eingabeblatt(b: Schemas['ZmEingabeblatt'])}
  <dl class="facts">
    <div class="fact"><dt>{t('zm.ust_idnr')}</dt><dd class="mono">{b.ust_idnr ?? ''}</dd></div>
    <div class="fact"><dt>{t('hand.zeitraum')}</dt><dd class="mono">{b.period}</dd></div>
  </dl>
  <ol class="blatt" data-testid="eingabeblatt">
    {#each b.rows as l, i (i)}
      <li>
        <span class="mono">{l.ust_idnr}</span>
        <span>{t(`zm.art.${l.kind}` as Key)} <span class="mono quiet">{l.kind}</span></span>
        <span class="num mono">{l.amount}</span>
        {#if !druck}<button type="button" class="btn" onclick={() => kopieren(`${l.ust_idnr};${l.amount};${l.kind}`)} aria-label={t('hand.kopieren.wert', { wert: l.ust_idnr })}>{t('hand.kopieren')}</button>{/if}
      </li>
    {/each}
  </ol>
{/snippet}

<div class="frame">
  {#if !druck}<header class="top"><Crumbs trail={[[t('nav.steuern'), '#/steuern/meldungen'], [z?.name ?? meldung, zurueck]]} current={t('fr.titel')} /></header>{/if}
  <main class="col">
    <Refusal {error} />
    {#if druck && blatt}
      <h1>{z?.name}</h1>
      {@render eingabeblatt(blatt)}
    {:else if z && z.state === 'uebermittelt'}
      <h1>{t('fertig.titel')}</h1>
      <dl class="facts">
        {#if letzte}
          <div class="fact"><dt>{t('fertig.ticket')}</dt><dd class="mono" data-testid="transferticket">{letzte.transferticket}</dd></div>
          <div class="fact"><dt>{t('fertig.wann')}</dt><dd>{letzte.transmitted_on ? datum(letzte.transmitted_on) : ''}</dd></div>
        {/if}
        <div class="fact"><dt>{t('fertig.weg')}</dt><dd>{t(letzte?.weg === 'eric' ? 'meldung.weg.eric' : 'fr.weg.von_hand')}</dd></div>
      </dl>
      {#if flag('eric')}<Warnungen warnungen={(z.warnings ?? []).filter((w) => w.code === 'accepted_twice')} />{/if}
      <Naechster text={z.next_step.text} action={t('zm.zurueck')} href={zurueck} />
    {:else if z && z.state === 'freigegeben' && blatt && !wieder}
      <h1>{t('hand.titel')}</h1>
      <Warnungen warnungen={[...(z?.warnings ?? []), ...warnungen]} />
      <Naechster text={t(z.wege.some((w) => w.weg === 'eric' && !w.refusal) ? 'fr.eric.naechster' : 'hand.naechster')} attn />
      {#if blatt.outdated}<p class="note attn">{t('fr.veraltet')}</p>{/if}
      {#if flag('eric')}<ElsterWeg meldung={z.meldung} befehl="zusammenfassende_meldung.transmit" wege={z.wege} release={z.release} begonnen={z.begun_by_hand} veraltet={blatt.outdated} {laden} erneut={() => (wieder = true)} />{/if}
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
        <h1>{t(z.state === 'berichtigung_noetig' ? 'fr.titel.again' : 'fr.titel')}</h1>
        <p class="quiet">{z.name}</p>
      </div>
      {#if z.release?.state === 'verfallen'}<p class="note attn">{t('fr.veraltet')}</p>{/if}
      {#if flag('eric')}<Warnungen warnungen={z.warnings ?? []} />{/if}
      <section>
        <h2 class="label"><span>{t('fr.werte')}</span><span class="mono quiet" data-testid="hash">{t('fr.hash', { hash })}</span></h2>
        <ul class="vals">
          {#each zeilen as l (l.ust_idnr + l.kind)}<li><span><span class="mono">{l.ust_idnr}</span> · {t(`zm.art.${l.kind}` as Key)}</span><span class="num">{geld(l.amount)}</span></li>{/each}
          <li class="summe"><span>{t('zm.sum')}</span><span class="num">{geld(z.total)}</span></li>
        </ul>
      </section>
      <Absender stand={z.stand} zm warnings={(z as { warnings?: { code: string; text: string }[] }).warnings} />
      <fieldset class="wege">
        <legend class="label">{t('fr.weg')}</legend>
        {#each z.wege as w (w.weg)}
          <label class="opt" class:on={weg === w.weg}>
            <input type="radio" name="weg" value={w.weg} bind:group={weg} disabled={!!w.refusal} />
            <strong>{t(w.weg === 'eric' ? 'fr.weg.eric' : 'fr.weg.von_hand')}</strong>
            {#if w.weg === 'eric'}<span class="quiet">{w.refusal ?? t(w.mode === 'test' ? 'fr.eric.probe' : 'fr.weg.eric.side')}</span>{/if}
          </label>
        {/each}
      </fieldset>
      <label class="check big"><input type="checkbox" bind:checked={geprueft} disabled={!!z.release_missing} /> <span>{t('fr.geprueft')}</span></label>
      <div class="knopf">
        <button type="button" class="btn primary large" disabled={!!fehlt || busy} onclick={freigeben}>{t(probe ? 'fr.eric.knopf.probe' : weg === 'eric' ? 'fr.eric.knopf' : 'fr.knopf')}</button>
        <p class="quiet" aria-live="polite" data-testid="fehlt">{fehlt ?? t(probe ? 'fr.eric.danach.probe' : weg === 'eric' ? 'fr.eric.danach' : 'fr.danach')}</p>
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
  .opt {
    display: grid;
    grid-template-columns: auto minmax(0, 1fr);
    gap: var(--s1) var(--s3);
    align-items: center;
    min-height: 52px;
    padding: var(--s2) 0;
    border-bottom: var(--hairline);
  }
  .opt input {
    width: 18px;
    height: 18px;
    margin: 0;
    accent-color: var(--accent);
  }
  .opt .quiet {
    grid-column: 2;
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
