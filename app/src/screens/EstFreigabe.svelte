<script lang="ts">
  // The Freigabe of an Einkommensteuererklärung inside the shared Freigabe screen: the values by
  // form and Anlage with the hash, the estimate labelled as such, the open points with their
  // checkbox, the way "Von Hand in Mein ELSTER", the joint liability and the confirmation for both
  // Personen; then the input sheet with "Kopieren", the Transferticket, and the state after filing.
  import { command, query } from '../lib/api'
  import { t, datum } from '../lib/i18n.svelte'
  import { tip } from '../lib/tip'
  import { toast } from '../lib/toast.svelte'
  import { eur, vorname, type EstMeldung, type EstBlatt } from '../lib/est.svelte'
  import Crumbs from '../lib/Crumbs.svelte'
  import Naechster from '../lib/Naechster.svelte'
  import Refusal from '../lib/Refusal.svelte'
  import Warnungen from '../lib/Warnungen.svelte'
  import ErweiterungEinschub from '../lib/ErweiterungEinschub.svelte'

  let { id, druck = false }: { id: string; druck?: boolean } = $props()
  let m = $state<EstMeldung | null>(null)
  let blatt = $state<EstBlatt | null>(null)
  let error = $state<unknown>(null)
  let warnungen = $state<{ code: string; text: string }[]>([])
  // Transferticket, day and next steps as est.meldung_lesen returns them, also after a reload.
  const fertig = $derived(m?.uebermittelt ?? null)
  async function laden() {
    try {
      const x = await query('est.meldung_lesen', { meldung: id })
      blatt = x.zustand === 'freigegeben' || druck ? await query('est.eingabeblatt', { meldung: id }).catch(() => null) : null
      m = x
    } catch (x) {
      error = x
    }
  }
  laden()

  let gelesen = $state(false)
  let beide = $state(false)
  let busy = $state(false)
  // A hosted build may charge the Erklärung before its Freigabe (ErweiterungEinschub).
  let bezahlt = $state(true)
  const zwei = $derived((m?.personen.length ?? 0) === 2 && !!m?.haftung)
  const sperrt = $derived(m?.offene_punkte.filter((p) => p.sperrt) ?? [])
  const fehlt = $derived.by((): string | null => {
    if (!m) return null
    if (sperrt.length) return sperrt[0].text
    if (m.offene_punkte.length && !gelesen) return t('ef.fehlt.gelesen')
    if (zwei && !beide) return t('ef.fehlt.beide')
    if (!bezahlt) return t('ef.fehlt.einschub')
    return null
  })
  const hash = $derived(m ? m.stand_hash.replace(/^sha256:/, '').slice(0, 12).replace(/(.{4})(?=.)/g, '$1 ') : '')
  const gruppen = $derived(m ? [...new Set(m.werte.map((w) => w.anlage))].map((a) => [a, m!.werte.filter((w) => w.anlage === a)] as const) : [])
  const wer = (p: number | string | null | undefined) => (p === null || p === undefined ? '' : typeof p === 'number' ? vorname(m?.personen[p] ?? '') : p === 'a' || p === 'b' ? vorname(m?.personen[p === 'a' ? 0 : 1] ?? '') : p)
  const zahl = (w: string) => (/^-?\d+(\.\d+)?$/.test(w) ? eur(w) : w)

  async function freigeben() {
    if (!m || fehlt) return
    busy = true
    error = null
    try {
      const r = await command('est.freigeben', { meldung: id, hash: m.stand_hash, offene_punkte_gelesen: true, ...(zwei ? { fuer_beide: true } : {}) })
      warnungen = r.warnungen ?? []
      await command('est.uebermitteln', { meldung: id })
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
    busy = true
    error = null
    try {
      await command('est.als_uebermittelt_vermerken', { meldung: id, transferticket: ticket.trim() })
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
</script>

{#snippet eingabeblatt(b: EstBlatt)}
  <ol class="blatt" data-testid="eingabeblatt">
    {#each b.zeilen as z, i (i)}
      <li>
        <span class="mono quiet">{z.anlage}{z.zeile ? ' · ' + t('anl.zeile', { n: z.zeile }) : ''}</span>
        <span>{z.bezeichnung}{#if z.person}<span class="quiet">, {wer(z.person)}</span>{/if}</span>
        <span class="num">{z.wert}</span>
        {#if !druck}<button type="button" class="btn" onclick={() => kopieren(z.wert)} aria-label={t('hand.kopieren.wert', { wert: z.bezeichnung })}>{t('hand.kopieren')}</button>{/if}
      </li>
    {/each}
  </ol>
  {#each b.hinweise as h (h)}<p class="note">{h}</p>{/each}
{/snippet}

<div class="frame">
  {#if !druck}<header class="top"><Crumbs trail={[[t('pv.title'), '#/privat/est/ergebnis']]} current={t('fr.titel')} /></header>{/if}
  <main class="col">
    <Refusal {error} />
    {#if druck && blatt}
      <h1>{m?.bezeichnung}</h1>
      {@render eingabeblatt(blatt)}
    {:else if m && (m.zustand === 'uebermittelt' || fertig)}
      <h1>{t('fertig.titel')}</h1>
      <dl class="facts">
        {#if fertig}<div class="fact"><dt><span class="term" use:tip={t('hand.ticket.tip')}>{t('fertig.ticket')}</span></dt><dd class="mono" data-testid="transferticket">{fertig.transferticket}</dd></div>
          <div class="fact"><dt>{t('fertig.wann')}</dt><dd>{datum(fertig.uebermittelt_am)}</dd></div>{/if}
        <div class="fact"><dt>{t('fertig.weg')}</dt><dd>{m.weg}</dd></div>
        {#if m.schaetzung}<div class="fact"><dt>{t(Number(m.schaetzung.erstattung) < 0 ? 'es.nachzahlung' : 'es.erstattung')}</dt><dd><strong>{eur(String(m.schaetzung.erstattung).replace('-', ''))}</strong> <span class="small quiet">{m.schaetzung.hinweis}</span></dd></div>{/if}
      </dl>
      {#if fertig}<section><h2 class="label">{t('ef.weiter')}</h2><p>{fertig.wie_es_weitergeht}</p></section>{/if}
      {#each m.abweichungen as a (a.schluessel)}<p class="note attn">{t('ef.abweichung', { was: a.schluessel, alt: a.uebermittelt ?? '', neu: a.berechnet ?? '' })}</p>{/each}
      <Naechster text={t('ef.fertig')} action={t('es.ergebnis.open')} href="#/privat/est/ergebnis" />
    {:else if m && m.zustand === 'freigegeben' && blatt}
      <h1>{t('hand.titel')}</h1>
      <Warnungen {warnungen} />
      <Naechster text={t('hand.naechster')} attn />
      {#if blatt.veraltet}<p class="note attn">{t('fr.veraltet')}</p>{/if}
      <section>
        <h2 class="label"><span class="term" use:tip={t('hand.blatt.tip')}>{t('hand.blatt')}</span><a class="link-btn" href={`#/steuern/${id}/freigabe/druck`}>{t('hand.druck')}</a></h2>
        {@render eingabeblatt(blatt)}
      </section>
      {#each m.anlage_euer as a (a)}<p class="note">{a}</p>{/each}
      <form class="ticket" onsubmit={vermerken}>
        <label class="field" for="ef-ticket"><span><span class="term" use:tip={t('hand.ticket.tip')}>{t('hand.ticket')}</span></span><input id="ef-ticket" class="mono" bind:value={ticket} autocomplete="off" required /></label>
        <button class="btn primary large" disabled={busy || !ticket.trim()}>{t('hand.vermerken')}</button>
      </form>
    {:else if m}
      <div class="head">
        <h1>{t('fr.titel')}</h1>
        <p class="quiet">{m.bezeichnung} · {m.personen.join(', ')}</p>
      </div>
      {#if m.freigabe?.zustand === 'verfallen'}<p class="note attn">{t('fr.veraltet')}</p>{/if}
      <section>
        <h2 class="label"><span class="term" use:tip={t('fr.werte.tip')}>{t('fr.werte')}</span><span class="mono quiet" data-testid="hash">{t('fr.hash', { hash })}</span></h2>
        {#each gruppen as [a, ws] (a)}
          <h3 class="anlage">{a}</h3>
          <ul class="vals">{#each ws as w (w.schluessel)}<li><span>{#if w.zeile}<span class="mono quiet">{t('anl.zeile', { n: w.zeile })}</span> {/if}{w.bezeichnung}{#if w.person !== null && w.person !== undefined}<span class="quiet">, {wer(w.person)}</span>{/if}</span><span class="num">{zahl(w.wert)}</span></li>{/each}</ul>
        {/each}
      </section>
      <section class="schaetzung">
        <h2 class="label">{t('ef.schaetzung')}</h2>
        {#if m.schaetzung}
          <p><strong>{eur(String(m.schaetzung.erstattung).replace('-', ''))}</strong> {t(Number(m.schaetzung.erstattung) < 0 ? 'es.nachzahlung' : 'es.erstattung')}</p>
          <p class="small quiet">{m.schaetzung.hinweis}</p>
        {:else}<p class="small">{t('ef.schaetzung.zurueck')}</p>{/if}
      </section>
      {#if m.offene_punkte.length}
        <section class="note attn">
          <p><strong>{t('ef.offen', { n: m.offene_punkte.length })}</strong></p>
          <ul class="plain">{#each m.offene_punkte as p, i (i)}<li>{p.text}</li>{/each}</ul>
          <label class="check"><input type="checkbox" bind:checked={gelesen} disabled={!!sperrt.length} /> <span>{t('ef.gelesen')}</span></label>
        </section>
      {/if}
      {#each m.anlage_euer as a (a)}<p class="note">{a}</p>{/each}
      <fieldset class="wege">
        <legend class="label">{t('fr.weg')}</legend>
        <label class="opt on"><input type="radio" name="weg" checked /> <strong>{m.weg}</strong></label>
      </fieldset>
      {#if zwei}
        <section>
          <p data-testid="haftung">{m.haftung}</p>
          <label class="check big"><input type="checkbox" bind:checked={beide} /> <span>{t('ef.beide', { a: vorname(m.personen[0]), b: vorname(m.personen[1]) })}</span></label>
        </section>
      {/if}
      <ErweiterungEinschub ort="est.freigabe" daten={{ meldung: id }} bind:frei={bezahlt} />
      <div class="knopf">
        <button type="button" class="btn primary large" disabled={!!fehlt || busy} onclick={freigeben}>{t('fr.knopf')}</button>
        <p class="quiet" aria-live="polite" data-testid="fehlt">{fehlt ?? t('ef.danach')}</p>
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
  .anlage {
    font-size: var(--fs-sm);
    margin: var(--s4) 0 var(--s1);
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
  .blatt li {
    grid-template-columns: 9em minmax(0, 1fr) auto auto;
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
