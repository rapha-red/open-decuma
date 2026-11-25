<script lang="ts">
  // The Freigabe of a Lohnsteuer-Anmeldung inside the shared Freigabe screen: the values with the
  // hash, "Ich habe die Werte geprüft", the way "Von Hand in Mein ELSTER"; the Freigabe is a
  // critical Command (second factor, the shared step-up). Then the input sheet with "Kopieren",
  // the Transferticket and the state after filing with the payment.
  import { command, query, type Schemas } from '../../lib/api'
  import { t, datum } from '../../lib/i18n.svelte'
  import { geld } from '../../lib/buch'
  import { toast } from '../../lib/toast.svelte'
  import { siehtLohn, zeitraumName, type Anmeldung } from '../../lib/lohn'
  import Crumbs from '../../lib/Crumbs.svelte'
  import Naechster from '../../lib/Naechster.svelte'
  import Refusal from '../../lib/Refusal.svelte'
  import Warnungen from '../../lib/Warnungen.svelte'

  let { zeitraum, druck = false }: { zeitraum: string; druck?: boolean } = $props()
  const zurueck = $derived(`#/lohn/meldungen/lsta-${zeitraum}`)
  const titel = $derived(t("lohn.lsta.titel", { zeitraum: zeitraumName(zeitraum) }))
  let a = $state<Anmeldung | null>(null)
  let blatt = $state<Schemas['LstaEingabeblatt'] | null>(null)
  let error = $state<unknown>(null)
  let warnungen = $state<{ code: string; text: string }[]>([])
  async function laden() {
    try {
      const x = await query('lohnsteuer_anmeldung.lesen', { zeitraum })
      blatt = x.zustand === 'freigegeben' || druck ? await query('lohnsteuer_anmeldung.eingabeblatt', { zeitraum }).catch(() => null) : null
      a = x
    } catch (e) {
      error = e
    }
  }
  if (siehtLohn()) laden()

  let geprueft = $state(false)
  let busy = $state(false)
  const hash = $derived(a ? a.stand_hash.replace(/^sha256:/, '').slice(0, 12).replace(/(.{4})(?=.)/g, '$1 ') : '')
  const fehlt = $derived(a?.freigabe_fehlt?.text ?? (geprueft ? null : t('fr.fehlt.geprueft')))
  const wert = (kz: string, w: string | number) => (kz === '86' ? String(w) : geld(w))
  async function freigeben() {
    if (!a || fehlt) return
    busy = true
    error = null
    try {
      const r = await command('lohnsteuer_anmeldung.freigeben', { zeitraum, hash: a.stand_hash, geprueft: true })
      warnungen = r.warnungen ?? []
      await command('lohnsteuer_anmeldung.uebermitteln', { zeitraum })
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
      await command('lohnsteuer_anmeldung.als_uebermittelt_vermerken', { zeitraum, transferticket: ticket.trim() })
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
  const letzte = $derived(a?.uebermittelt.at(-1) ?? null)
</script>

{#snippet eingabeblatt(b: Schemas['LstaEingabeblatt'])}
  <ol class="blatt" data-testid="eingabeblatt">
    {#each b.zeilen as z, i (i)}
      <li>
        <span class="mono quiet">{z.zeile ? t('anl.zeile', { n: z.zeile ?? '' }) : ''}{z.kennzahl ? ' · Kz ' + z.kennzahl : ''}</span>
        <span>{z.bezeichnung}</span>
        <span class="num mono">{z.wert}</span>
        {#if !druck}<button type="button" class="btn" onclick={() => kopieren(z.wert)} aria-label={t('hand.kopieren.wert', { wert: z.bezeichnung })}>{t('hand.kopieren')}</button>{/if}
      </li>
    {/each}
  </ol>
{/snippet}

<div class="frame">
  {#if !druck}<header class="top"><Crumbs trail={[[t('nav.lohn'), '#/lohn/meldungen'], [titel, zurueck]]} current={t('fr.titel')} /></header>{/if}
  <main class="col">
    <!-- one message: without "Sieht Lohn" the note, never also the refusal of the read -->
    {#if !siehtLohn()}<p class="note">{t('lohn.kein_recht')}</p>{:else}<Refusal {error} />{/if}
    {#if druck && blatt}
      <h1>{titel}</h1>
      {@render eingabeblatt(blatt)}
    {:else if a && a.zustand === 'uebermittelt'}
      <h1>{t('fertig.titel')}</h1>
      <dl class="facts">
        {#if letzte}
          <div class="fact"><dt>{t('fertig.ticket')}</dt><dd class="mono" data-testid="transferticket">{letzte.transferticket}</dd></div>
          <div class="fact"><dt>{t('fertig.wann')}</dt><dd>{datum(letzte.uebermittelt_am)}</dd></div>
        {/if}
        <div class="fact"><dt>{t('fertig.weg')}</dt><dd>{t('fr.weg.von_hand')}</dd></div>
      </dl>
      <Naechster text={a.naechster_schritt.text} action={t('lohn.lsta.zurueck')} href={zurueck} />
    {:else if a && a.zustand === 'freigegeben' && blatt}
      <h1>{t('hand.titel')}</h1>
      <Warnungen {warnungen} />
      <Naechster text={t('hand.naechster')} attn />
      {#if blatt.veraltet}<p class="note attn">{t('fr.veraltet')}</p>{/if}
      <section>
        <h2 class="label"><span>{t('hand.blatt')}</span><a class="link-btn" href={`#/steuern/lsta-${zeitraum}/freigabe/druck`}>{t('hand.druck')}</a></h2>
        {@render eingabeblatt(blatt)}
      </section>
      <form class="ticket" onsubmit={vermerken}>
        <label class="field" for="lsta-ticket"><span>{t('hand.ticket')}</span><input id="lsta-ticket" class="mono" bind:value={ticket} autocomplete="off" required /></label>
        <button class="btn primary large" disabled={busy || !ticket.trim()}>{t('hand.vermerken')}</button>
      </form>
    {:else if a}
      <div class="head">
        <h1>{t(a.zustand === 'berichtigung_noetig' ? 'fr.titel.again' : 'fr.titel')}</h1>
        <p class="quiet">{titel}</p>
      </div>
      {#if a.freigabe?.zustand === 'verfallen'}<p class="note attn">{t('fr.veraltet')}</p>{/if}
      <section>
        <h2 class="label"><span>{t('fr.werte')}</span><span class="mono quiet" data-testid="hash">{t('fr.hash', { hash })}</span></h2>
        <ul class="vals">
          {#each a.kennzahlen as k (k.kz)}<li><span>{#if k.zeile}<span class="mono quiet">{t('anl.zeile', { n: k.zeile ?? '' }) + ' '}</span>{/if}{k.bezeichnung + ' '}<span class="mono quiet">Kz {k.kz}</span></span><span class="num">{wert(k.kz, k.wert)}</span></li>{/each}
        </ul>
      </section>
      <fieldset class="wege">
        <legend class="label">{t('fr.weg')}</legend>
        <label class="opt on"><input type="radio" name="weg" checked /> <strong>{t('fr.weg.von_hand')}</strong></label>
      </fieldset>
      <label class="check big"><input type="checkbox" bind:checked={geprueft} disabled={!!a.freigabe_fehlt} /> <span>{t('fr.geprueft')}</span></label>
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
