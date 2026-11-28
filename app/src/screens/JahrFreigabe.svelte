<script lang="ts">
  // The Freigabe of a yearly return inside the shared Freigabe screen: the lines with the hash of the
  // Meldungsstand, the points that depend on the case (seen), "Ich habe die Werte geprüft", the way
  // "Von Hand in Mein ELSTER". The Freigabe is a critical Command (second factor, the shared step-up).
  // Then the input sheet with "Kopieren" per value and the Transferticket. The E-Bilanz has no portal
  // form: after the Freigabe it is recorded with its day and Transferticket once handed in with a
  // program that has the official interface.
  import { t, datum } from '../lib/i18n.svelte'
  import { geld } from '../lib/buch'
  import { toast } from '../lib/toast.svelte'
  import { jahrMeldung, ohneFormular, einkunftsart, prozent, sichtLesen, freigeben, uebermitteln, vermerken, extern, type Sicht, type Blattzeile, type Warnung } from '../lib/jahr'
  import type { Key } from '../lib/strings'
  import Crumbs from '../lib/Crumbs.svelte'
  import Naechster from '../lib/Naechster.svelte'
  import Refusal from '../lib/Refusal.svelte'
  import Warnungen from '../lib/Warnungen.svelte'

  let { id, druck = false }: { id: string; druck?: boolean } = $props()
  const j = $derived(jahrMeldung(id)!)
  const zurueck = $derived(`#/steuern/${id}`)
  let m = $state<Sicht | null>(null)
  let blatt = $state<Blattzeile[]>([])
  let ticket = $state('')
  let am = $state('')
  const letzte = $derived(m?.abgegeben.at(-1) ?? null)
  let error = $state<unknown>(null)
  let warnungen = $state<Warnung[]>([])
  let busy = $state(false)
  async function laden() {
    try {
      m = await sichtLesen(j.art, j.jahr)
      // the sheet of a released return: starting the Übermittlung again only repeats its record
      if (m.zustand === 'freigegeben' && !ohneFormular(j.art)) {
        const r = await uebermitteln(j.art, j.jahr)
        blatt = r.blatt
        if (!warnungen.length) warnungen = r.warnungen
      }
    } catch (e) {
      error = e
    }
  }
  laden()

  let geprueft = $state(false)
  let gesehen = $state(false)
  let abweichung = $state(false)
  const muss = $derived(!!m && (m.markierungen.length > 0 || false))
  const abweicht = $derived(!!m && (m.differenzen.length > 0 || m.zm.length > 0))
  const hash = $derived(m ? m.stand_hash.slice(0, 12).replace(/(.{4})(?=.)/g, '$1 ') : '')
  const fehlt = $derived.by(() => {
    if (!m) return null
    if (m.zustand === 'wartet_auf_jahresabschluss' || m.zustand === 'nicht_erzeugt' || m.nichtUnterstuetzt || m.rueckfragen.length || m.offen.length) return m.naechster
    if (muss && !gesehen) return t('je.fr.marken')
    if (abweicht && !abweichung) return t('je.fr.abweichung')
    if (!geprueft) return t('fr.fehlt.geprueft')
    return null
  })
  const titel = $derived(t(`je.titel.${j.art}` as Key, { jahr: j.jahr }))
  const ergebnis = $derived(m && m.abschluss !== null ? geld(j.art === 'euer' ? m.abschluss : m.abschluss.replace('-', '')) : '')

  async function geben() {
    if (!m || fehlt) return
    busy = true
    error = null
    try {
      warnungen = await freigeben(j.art, j.jahr, m.stand_hash, { markierungen_gesehen: gesehen, abweichungen_bestaetigt: abweichung })
      geprueft = false
      await laden()
    } catch (e) {
      error = e
      await laden()
    } finally {
      busy = false
    }
  }
  async function vermerkt(ev: SubmitEvent) {
    ev.preventDefault()
    busy = true
    error = null
    try {
      if (ohneFormular(j.art)) await extern(j.art, j.jahr, ticket.trim(), am)
      else await vermerken(j.art, j.jahr, ticket.trim())
      toast(t('fertig.titel'))
      await laden()
    } catch (e) {
      error = e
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
</script>

{#snippet blattliste()}
  <ol class="blatt" data-testid="eingabeblatt">
    {#each blatt as z, i (i)}
      <li>
        <span class="mono quiet">{z.nr ?? ''}</span>
        <span>{z.bezeichnung}{#if z.formularzeile}{' '}<span class="quiet small">{z.formularzeile}</span>{/if}</span>
        <span class="num mono">{z.wert}</span>
        {#if !druck}<button type="button" class="btn" onclick={() => kopieren(z.wert)} aria-label={t('hand.kopieren.wert', { wert: z.bezeichnung })}>{t('hand.kopieren')}</button>{/if}
      </li>
    {/each}
  </ol>
{/snippet}

<div class="frame">
  {#if !druck}<header class="top"><Crumbs trail={[[t('nav.steuern'), '#/steuern/meldungen'], [titel, zurueck]]} current={t('fr.titel')} /></header>{/if}
  <main class="col">
    <Refusal {error} />
    {#if druck && blatt.length}
      <h1>{titel}</h1>
      {@render blattliste()}
    {:else if m && m.zustand === 'uebermittelt'}
      <h1>{t('fertig.titel')}</h1>
      <dl class="facts">
        {#if letzte}
          <div class="fact"><dt>{t('fertig.ticket')}</dt><dd class="mono" data-testid="transferticket">{letzte.transferticket ?? ''}</dd></div>
          {#if letzte.transmitted_on}<div class="fact"><dt>{t('fertig.wann')}</dt><dd>{datum(letzte.transmitted_on)}</dd></div>{/if}
        {/if}
        <div class="fact"><dt>{t('fertig.weg')}</dt><dd>{t(ohneFormular(j.art) ? 'je.eb.vermerken' : 'fr.weg.von_hand')}</dd></div>
        {#if ergebnis && j.art !== 'euer'}<div class="fact"><dt>{t(Number(m.abschluss) < 0 ? 'je.abschluss.erstattung' : 'je.abschluss.zahlen')}</dt><dd><strong>{ergebnis}</strong></dd></div>{/if}
      </dl>
      <Naechster text={m.naechster} action={t('je.fr.zurueck')} href={zurueck} />
    {:else if m && m.zustand === 'freigegeben'}
      <h1>{t(ohneFormular(j.art) ? 'je.eb.vermerken' : 'hand.titel')}</h1>
      <Warnungen {warnungen} />
      <Naechster text={ohneFormular(j.art) ? t('je.eb.abgeben') : t('hand.naechster')} attn />
      {#if !ohneFormular(j.art)}
        <section>
          <h2 class="label"><span>{t('hand.blatt')}</span><a class="link-btn" href={`#/steuern/${id}/freigabe/druck`}>{t('hand.druck')}</a></h2>
          {@render blattliste()}
        </section>
      {/if}
      <form class="ticket" onsubmit={vermerkt}>
        {#if ohneFormular(j.art)}<label class="field" for="je-am"><span>{t('je.eb.tag')}</span><input id="je-am" type="date" bind:value={am} required /></label>{/if}
        <label class="field" for="je-ticket"><span>{t('hand.ticket')}</span><input id="je-ticket" class="mono" bind:value={ticket} autocomplete="off" required /></label>
        <button class="btn primary large" disabled={busy || !ticket.trim() || (ohneFormular(j.art) && !am)}>{t(ohneFormular(j.art) ? 'je.eb.vermerken' : 'hand.vermerken')}</button>
      </form>
    {:else if m}
      <div class="head">
        <h1>{t(m.berichtigung ? 'fr.titel.again' : 'fr.titel')}</h1>
        <p class="quiet">{titel}{#if m.frist}{' · '}{t('frist.faellig', { datum: datum(m.frist) })}{/if}</p>
      </div>
      <section>
        <h2 class="label"><span>{t(ohneFormular(j.art) ? 'fr.werte.freigabe' : 'fr.werte')}</span><span class="mono quiet" data-testid="hash">{t('fr.hash', { hash })}</span></h2>
        <ul class="vals">
          {#each m.zeilen.filter((z) => z.wert !== null) as z (z.schluessel)}<li><span>{z.text}</span><span class="num">{prozent(z) ? t('je.prozent', { wert: (z.wert ?? '').replace('.', ',') }) : einkunftsart(j.art, z) ? t(`je.euer.art.${einkunftsart(j.art, z)}` as Key) : geld(z.wert)}</span></li>{/each}
          {#if ergebnis}<li class="summe"><span>{t(j.art === 'euer' ? 'je.abschluss.gewinn' : Number(m.abschluss) < 0 ? 'je.abschluss.erstattung' : 'je.abschluss.zahlen')}</span><span class="num hero" data-testid="ergebnis">{ergebnis}</span></li>{/if}
        </ul>
      </section>
      {#if m.markierungen.length}
        <section class="note attn">
          <p><strong>{t('je.marken')}</strong></p>
          <ul class="plain">{#each m.markierungen as k (k.schluessel)}<li>{k.titel}</li>{/each}</ul>
          <label class="check"><input type="checkbox" bind:checked={gesehen} /> <span>{t('je.marken.gesehen')}</span></label>
        </section>
      {/if}
      {#if abweicht}
        <section class="note attn">
          {#each m.differenzen as d (d.period + d.feld)}<p class="small">{t('je.abstimmung.differenz', { zeitraum: d.period, feld: d.feld, gemeldet: geld(d.gemeldet), buecher: geld(d.buecher) })}</p>{/each}
          {#each m.zm as d (d.period)}<p class="small">{t('je.abstimmung.zm', { zeitraum: d.period, gemeldet: geld(d.gemeldet), buecher: geld(d.buecher) })}</p>{/each}
          <label class="check"><input type="checkbox" bind:checked={abweichung} /> <span>{t('je.abstimmung.bestaetigt')}</span></label>
        </section>
      {/if}
      <fieldset class="wege">
        <legend class="label">{t('fr.weg')}</legend>
        <label class="opt on"><input type="radio" name="weg" checked /> <strong>{t(ohneFormular(j.art) ? 'je.eb.vermerken' : 'fr.weg.von_hand')}</strong>{#if !ohneFormular(j.art)}{' '}<span class="quiet weg-zeile">{t('fr.weg.von_hand.side')}</span>{/if}</label>
      </fieldset>
      <label class="check big"><input type="checkbox" bind:checked={geprueft} disabled={!!m.rueckfragen.length || m.zustand === 'wartet_auf_jahresabschluss'} /> <span>{t('fr.geprueft')}</span></label>
      <div class="knopf">
        <button type="button" class="btn primary large" disabled={!!fehlt || busy} onclick={geben}>{t(ohneFormular(j.art) ? 'je.eb.knopf' : 'fr.knopf')}</button>
        <p class="quiet" aria-live="polite" data-testid="fehlt">{fehlt ?? t(ohneFormular(j.art) ? 'je.eb.abgeben' : 'fr.danach')}</p>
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
  .blatt,
  .plain {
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
    grid-template-columns: 3em minmax(0, 1fr) auto auto;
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
  /* Phone: number and label on the first row, value and Kopieren on the second; the label spans the
     button's column so a long label never squeezes the value under the button. */
  @media (max-width: 760px) {
    .blatt li {
      grid-template-columns: 3em minmax(0, 1fr) auto;
    }
    .blatt li > :nth-child(2) {
      grid-column: 2 / -1;
      grid-row: 1;
    }
    .blatt li > :nth-child(3) {
      grid-column: 1 / 3;
      grid-row: 2;
    }
    .blatt li > :nth-child(4) {
      grid-column: 3;
      grid-row: 2;
    }
  }
</style>
