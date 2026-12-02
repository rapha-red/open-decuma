<script lang="ts">
  // The Freigabe, full screen without the shell, in this order: the values with the hash of the
  // Meldungsstand, the checks of the Formulardefinition, the rules with their sources, the
  // open Vorgänge with their checkbox, the Übermittlungsweg, "Ich habe die Werte geprüft", the
  // button with one line naming the one thing missing. After the Freigabe: the input sheet with
  // "Kopieren" per value and the Transferticket; after that the confirmation.
  import KuAdvance from '../lib/KuAdvance.svelte'
  import { t, datum } from '../lib/i18n.svelte'
  import { command, ohneBefehle } from '../lib/api'
  import { app, berater, flag } from '../lib/app.svelte'
  import Pruefvermerk from '../lib/Pruefvermerk.svelte'
  import { seg } from '../lib/router.svelte'
  import { tip } from '../lib/tip'
  import { toast } from '../lib/toast.svelte'
  import { geld } from '../lib/buch'
  import type { Key } from '../lib/strings'
  import { lesen, ausfuehren, meldungLesen, labelVon, rundung, type Meldung, type Eingabeblatt } from '../lib/steuern'
  import Crumbs from '../lib/Crumbs.svelte'
  import Naechster from '../lib/Naechster.svelte'
  import Refusal from '../lib/Refusal.svelte'
  import Organkreis from '../lib/Organkreis.svelte'
  import Blatt from '../lib/Blatt.svelte'
  import Absender from '../lib/Absender.svelte'
  import ElsterWeg from '../lib/ElsterWeg.svelte'

  const id = seg()[1]
  let m = $state<Meldung | null>(null)
  let blatt = $state<Eingabeblatt | null>(null)
  let error = $state<unknown>(null)
  let warnungen = $state<{ code: string; text: string }[]>([])
  async function laden() {
    try {
      // both at once, so the screen never shows the release form of a Meldung already released
      const x = await meldungLesen(id)
      blatt = x.state === 'freigegeben' ? await lesen<Eingabeblatt>('filing.input_sheet', { meldung: id }) : null
      m = x
    } catch (e) {
      error = e
    }
  }
  // Directly to ELSTER (flag eric): its way; the rest is ElsterWeg. `wieder`: released once more after
  // the Freigabe was used (a test transmission).
  let weg = $state('von_hand')
  let wieder = $state(false)
  const probe = $derived(m?.wege.some((w) => w.weg === weg && w.mode === 'test') ?? false)
  const ELSTER_HINWEISE = ['accepted_twice', 'transmission_unknown', 'transmission_not_recorded']
  const elster = $derived(m?.notices.filter((h) => ELSTER_HINWEISE.includes(h.code)) ?? [])
  laden()

  let geprueft = $state(false)
  let ohne = $state(false)
  let busy = $state(false)
  const offen = $derived(m?.open_cases ?? [])
  /** Unresolved Bankumsätze of the period (#141): a warning under Soll; under Ist each incoming one needs a reason. */
  const bank = $derived(m?.open_bank_transactions ?? [])
  let gruende = $state<Record<string, string>>({})
  const entfaellt = $derived(m?.state === 'entfaellt' || m?.organkreis === 'ja')
  /** What keeps the button disabled: a reason of the instance first, then the two checkboxes. */
  const fehlt = $derived.by((): { text: string; href?: string } | null => {
    if (!m) return null
    const f = m.release_missing
    if (f && !['vorgaenge_bestaetigen', 'bankumsaetze_bestaetigen', 'geprueft'].includes(f.code)) return { text: f.text, href: f.href ? (f.href.startsWith('#') ? f.href : '#' + f.href) : undefined }
    if (offen.length && !ohne) return { text: t('fr.fehlt.offen') }
    if (bank.some((b) => b.bank_transaction_id && !gruende[b.bank_transaction_id]?.trim())) return { text: t('fr.fehlt.bank') }
    if (!geprueft) return { text: t('fr.fehlt.geprueft') }
    return null
  })
  const hash = $derived(m ? m.stand_hash.replace(/^sha256:/, '').slice(0, 12).replace(/(.{4})(?=.)/g, '$1 ') : '')
  /** What goes out: every field with a value; the sums of the form stay on the Meldung. */
  const werte = $derived(m ? m.kennzahlen.filter((k) => k.kennzahl !== '83' && k.kind !== 'summe' && (Number(k.gemeldet) !== 0 || k.buchungen.length)) : [])
  const zeigen = (k: Meldung['result']) => (k.kind === 'angabe' && k.unit !== 'cent' ? k.gemeldet : geld(k.gemeldet))
  const fehlgeschlagen = $derived(m?.checks.filter((p) => !p.ok) ?? [])
  const zurMeldung = `#/steuern/${id}`

  async function freigeben() {
    if (!m || fehlt) return
    busy = true
    error = null
    try {
      const r = await ausfuehren('filing.release', { meldung: id, hash: m.stand_hash, werte: m.stand.werte, checked: true, ...(offen.length ? { without_cases: offen.map((v) => v.case_id) } : {}), ...(bank.length ? { without_bank_transactions: bank.flatMap((b) => (b.bank_transaction_id ? [{ bank_transaction_id: b.bank_transaction_id, reason: gruende[b.bank_transaction_id] }] : [])) } : {}) })
      warnungen = r.warnings ?? []
      wieder = false
      await ausfuehren('filing.transmit', { meldung: id, weg })
      geprueft = false
      await laden()
    } catch (e) {
      error = e
      // a changed Meldungsstand: show the values as they are now; released but not sent: the next step
      await laden()
    } finally {
      busy = false
    }
  }

  /** The payment providers failed checks of this code name, each once. */
  const anbieter = (code: string) => [...new Map(fehlgeschlagen.filter((p) => p.code === code && p.payment_provider).map((p) => [p.payment_provider!.payment_provider_id, p.payment_provider!])).values()]
  // Payments through providers: whether customers pay before the supply, the contract, or that the period is complete by the report.
  async function anbieterSetzen(f: () => Promise<unknown>) {
    busy = true
    error = null
    try {
      await f()
      await laden()
    } catch (e) {
      error = e
    } finally {
      busy = false
    }
  }

  // A team member without the right asks the Inhaber; nothing about the Meldung changes.
  let angefragt = $state<string | null>(null)
  async function anfragen() {
    busy = true
    error = null
    try {
      angefragt = (await command('release.request', { meldung: id })).requested_at
    } catch (e) {
      error = e
    } finally {
      busy = false
    }
  }

  let ticket = $state('')
  async function vermerken(e: SubmitEvent) {
    e.preventDefault()
    if (!m) return
    busy = true
    error = null
    try {
      if (m.release?.uebermittlung?.state !== 'begonnen') await ausfuehren('filing.transmit', { meldung: id, weg: 'von_hand' })
      await ausfuehren('filing.mark_as_transmitted', { meldung: id, transferticket: ticket.trim() })
      toast(t('fertig.titel'))
      await laden()
    } catch (x) {
      error = x
      await laden()
    } finally {
      busy = false
    }
  }
  const letzte = $derived(m?.versions.at(-1))
</script>

<div class="frame">
  <header class="top">
    <Crumbs trail={[[t('nav.steuern'), '#/steuern/fristen'], [m?.name ?? id, zurMeldung]]} current={t('fr.titel')} />
  </header>

  {#if !m}
    <main class="col"><Refusal {error} /></main>
  {:else if m.state === 'uebermittelt' && letzte}
    <main class="col">
      <div class="ok" aria-hidden="true"><svg viewBox="0 0 48 48" width="44" height="44"><circle cx="24" cy="24" r="22" /><path d="M14 25l7 7 14-15" /></svg></div>
      <h1>{t('fertig.titel')}</h1>
      <dl class="facts">
        <div class="fact"><dt><span class="term" use:tip={t('hand.ticket.tip')}>{t('fertig.ticket')}</span></dt><dd class="mono" data-testid="transferticket">{letzte.transferticket}</dd></div>
        <div class="fact"><dt>{t('fertig.wann')}</dt><dd>{datum(letzte.transmitted_on, letzte.transmitted_on.length > 10)}</dd></div>
        <div class="fact"><dt>{t('fertig.weg')}</dt><dd>{t(`meldung.weg.${letzte.weg}` as Key)}</dd></div>
        <div class="fact"><dt>{t(Number(m.result.gemeldet) < 0 ? 'meldung.erstattung' : 'meldung.zahllast')}</dt><dd><strong>{geld(String(m.result.gemeldet).replace('-', ''))}</strong>{#if m.frist && Number(m.result.gemeldet) > 0}&nbsp;· {t('frist.zahlbar', { datum: datum(m.frist.payment_until) })}{/if}</dd></div>
      </dl>
      {#each elster as h (h.code)}<p class="note attn" data-hinweis={h.code}>{h.text}</p>{/each}
      <Naechster text={m.next_step.text} action={t('fertig.zurueck')} href="#/steuern/fristen" />
      <p class="note">{t('fertig.nachher')}</p>
    </main>
  {:else if m.state === 'freigegeben' && blatt && !wieder}
    <main class="col">
      <div class="head">
        <h1>{t('hand.titel')}</h1>
        <p class="status attn"><span use:tip={t('zustand.freigegeben.tip')}>{t('hand.stand', { datum: datum(m.release?.am ?? '') })}</span></p>
      </div>
      {#each warnungen as w}<p class="note attn">{ohneBefehle(w.text)}</p>{/each}
      <Naechster text={t(m.wege.some((w) => w.weg === 'eric' && !w.refusal) ? 'fr.eric.naechster' : 'hand.naechster')} attn />
      {#if blatt.outdated}<p class="note attn">{t('fr.veraltet')}</p>{/if}
      {#each elster.filter((h) => h.code !== 'transmission_unknown') as h (h.code)}<p class="note attn" data-hinweis={h.code}>{h.text}</p>{/each}
      {#if flag('eric')}<ElsterWeg meldung={id} befehl="filing.transmit" wege={m.wege} release={m.release} begonnen={m.release?.uebermittlung?.state === 'begonnen'} veraltet={blatt.outdated} {laden} erneut={() => (wieder = true)} />{/if}
      <section>
        <h2 class="label"><span class="term" use:tip={t('hand.blatt.tip')}>{t('hand.blatt')}</span><a class="link-btn" href={`#/steuern/${id}/freigabe/druck`}>{t('hand.druck')}</a></h2>
        <Blatt {blatt} />
      </section>
      <form class="ticket-form" onsubmit={vermerken}>
        <label class="field ticket"><span><span class="term" use:tip={t('hand.ticket.tip')}>{t('hand.ticket')}</span></span><input class="mono" bind:value={ticket} autocomplete="off" required /></label>
        <div class="actions left">
          <button class="btn primary large" disabled={busy || !ticket.trim()}>{t('hand.vermerken')}</button>
        </div>
        <p class="quiet">{t('hand.zeile')}</p>
      </form>
      <Refusal {error} />
    </main>
  {:else}
    <main class="col">
      <div class="head">
        <h1>{t(entfaellt ? 'organ.entfaellt' : m.versions.length ? 'fr.titel.again' : 'fr.titel')}</h1>
        <p class="quiet">{m.name}{#if m.frist}{' · '}{t('frist.faellig', { datum: datum(m.frist.due_on) })}{/if}</p>
      </div>
      <Organkreis {m} neu={laden} />
      {#if m.release?.state === 'verfallen'}<p class="note attn">{t('fr.veraltet')}</p>{/if}
      {#each elster as h (h.code)}<p class="note attn" data-hinweis={h.code}>{h.text}</p>{/each}
      {#if m.frist?.folge}<p class="note attn">{(Number(m.result.gemeldet) <= 0 && m.frist.folge_ohne_zahllast) || m.frist.folge}</p>{/if}

      <section>
        <h2 class="label">
          {#if entfaellt}<span>{t('fr.werte.entfaellt')}</span>{:else}<span class="term" use:tip={t('fr.werte.tip')}>{t('fr.werte')}</span>{/if}
          <span class="mono quiet" data-testid="hash"><span use:tip={t('fr.hash.tip')}>{t('fr.hash', { hash })}</span></span>
        </h2>
        <ul class="vals">
          {#each werte as k (k.schluessel)}
            <li>
              <span>{labelVon(k)} {#if k.kennzahl}<span class="mono quiet">Kz {k.kennzahl}</span>{/if}{#if Number(k.difference) !== 0}<span class="quiet klein"> · {t('fr.differenz', { betrag: geld(k.difference) })}</span>{/if}</span>
              <span class="num">{zeigen(k)}</span>
            </li>
          {/each}
          <li class="sum">
            <span>{t(Number(m.result.gemeldet) < 0 ? 'meldung.erstattung' : 'meldung.zahllast')} <span class="mono quiet">Kz 83</span></span>
            <span class="num"><span class="hero" data-testid="ergebnis">{geld(String(m.result.gemeldet).replace('-', ''))}</span></span>
          </li>
        </ul>
      </section>

      <Absender stand={m.stand} warnings={(m as { warnings?: { code: string; text: string }[] }).warnings} />

      <Pruefvermerk meldung={id} />

      <section class="pruefungen">
        <h2 class="label"><span class="term" use:tip={t('fr.pruefungen.tip')}>{t('fr.pruefungen')}</span></h2>
        {#if fehlgeschlagen.length}
          <ul class="plain">{#each fehlgeschlagen as p, i (i)}<li class="status attn">{p.text}</li>{/each}</ul>
          {#each anbieter('payment_before_supply') as x (x.payment_provider_id)}
            <div class="actions left" role="group" aria-label={t('fr.before_supply', { name: x.name })} data-testid="before-supply"><span class="strong">{t('fr.before_supply', { name: x.name })}</span>{#each [true, false] as nie (nie)}<button type="button" class="btn" disabled={busy} onclick={() => anbieterSetzen(() => command('payment_provider.set_facts', { payment_provider_id: x.payment_provider_id, never_before_supply: nie }))}>{t(nie ? 'fr.before_supply.never' : 'fr.before_supply.possible')}</button>{/each}</div>
          {/each}
          {#each anbieter('payment_provider_contract') as x (x.payment_provider_id)}
            <div class="actions left" role="group" aria-label={t('fr.contract', { name: x.name })} data-testid="provider-contract"><span class="strong">{t('fr.contract', { name: x.name })}</span>{#each ['collects', 'buys_claim', 'platform_is_customer'] as const as c (c)}<button type="button" class="btn" disabled={busy} onclick={() => anbieterSetzen(() => command('payment_provider.set_contract', { payment_provider_id: x.payment_provider_id, contract: c }))}>{t(`fr.contract.${c}`, { name: x.name })}</button>{/each}</div>
          {/each}
          {#each anbieter('ist_supplies_unconfirmed') as x (x.payment_provider_id)}
            <div class="actions left"><button type="button" class="btn" disabled={busy} onclick={() => anbieterSetzen(() => command('payment_provider.set_facts', { payment_provider_id: x.payment_provider_id, ist_supplies_recorded: true }))} data-testid="ist-supplies">{t('fr.ist_supplies')}</button></div>
          {/each}
          {#each fehlgeschlagen.filter((p) => p.ku_advance) as p (p.ku_advance!.payment_id + p.ku_advance!.supplied_on)}<KuAdvance a={p.ku_advance!} fertig={laden} />{/each}
          {#each anbieter('provider_payments_unconfirmed') as x (x.payment_provider_id)}
            <div class="actions left"><button type="button" class="btn" disabled={busy} onclick={() => anbieterSetzen(() => command('payment_provider.confirm_payments', { payment_provider_id: x.payment_provider_id, first_day: m!.period.von, last_day: m!.period.bis }))} data-testid="provider-payments">{t('fr.provider_payments', { name: x.name })}</button></div>
          {/each}
        {:else}
          <p class="status an">{t('fr.pruefungen.ok', { n: m.checks.length })}</p>
        {/if}
      </section>

      <section>
        <h2 class="label"><span class="term" use:tip={t('meldung.regeln.tip')}>{t('meldung.regeln')}</span></h2>
        <ul class="plain regeln">
          {#each m.rules as r}
            <li><span>{t(`meldung.regel.${r.kind}` as Key)} {r.kennung}, {datum(r.valid_from)}</span><a class="quiet" href={r.quelle_url} rel="noreferrer noopener" target="_blank">{t('meldung.quelle')}</a></li>
          {/each}
          {#each m.formular.rundung as r}
            <li><span use:tip={r.quelle.text}>{rundung(r)}</span><a class="quiet" href={r.quelle.url} rel="noreferrer noopener" target="_blank">{t('meldung.quelle')}</a></li>
          {/each}
        </ul>
        {#each m.notices.filter((h) => h.code.startsWith('rundung_') && h.code.endsWith('_vorsteuer')) as h (h.code)}<p class="note attn" data-hinweis={h.code}>{h.text}</p>{/each}
      </section>

      {#if offen.length && !entfaellt}
        <section class="note attn">
          <p><strong>{t('meldung.offen', { n: offen.length })}</strong></p>
          <ul class="plain">
            {#each offen as v (v.case_id)}
              <li>{v.belegdatum ? t('meldung.offen.vorgang', { datum: datum(v.belegdatum) }) : t('meldung.offen.ohne_datum')}{#if v.wirkung}<span class="quiet"> · {t('meldung.offen.wirkung', { betrag: geld(v.wirkung.zahllast) })}</span>{/if} <a href={`#/eingang/${v.case_id}`}>{t('fr.offen.klaeren')}</a></li>
            {/each}
          </ul>
          <label class="check"><input type="checkbox" bind:checked={ohne} /> <span>{t('fr.offen.ohne')}</span></label>
        </section>
      {/if}

      {#if bank.length && !entfaellt}
        <section class="note attn" data-testid="bankumsaetze">
          <p><strong>{t('fr.bank', { n: bank.length })}</strong></p>
          <ul class="plain">
            {#each bank as b, n (b.bank_transaction_id ?? n)}
              <li>{b.zeile} <a href="#/ausgaben/zahlungen">{t('fr.offen.klaeren')}</a>
                {#if b.bank_transaction_id}<label class="field"><span>{t('fr.bank.grund')}</span><input type="text" bind:value={gruende[b.bank_transaction_id]} /></label>{/if}
              </li>
            {/each}
          </ul>
        </section>
      {/if}

      {#if !entfaellt}
        <fieldset class="wege">
          <legend class="label">{t('fr.weg')}</legend>
          {#each m.wege as w (w.weg)}
            <label class="opt" class:on={weg === w.weg}>
              <input type="radio" name="weg" value={w.weg} bind:group={weg} disabled={!!w.refusal} />
              {#if w.weg === 'eric'}
                <strong>{t('fr.weg.eric')}</strong>
                <span class="quiet weg-zeile">{w.refusal ?? t(w.mode === 'test' ? 'fr.eric.probe' : 'fr.weg.eric.side')}</span>
              {:else}
                <strong><span class="term" use:tip={t('fr.weg.von_hand.tip')}>{t('fr.weg.von_hand')}</span></strong>
                <span class="quiet weg-zeile">{t('fr.weg.von_hand.side')}</span>
              {/if}
            </label>
          {/each}
        </fieldset>

        {#if berater()}
        <!-- No Freigabe for a Berater: the Prüfvermerk instead. -->
        <section class="release">
          <p>{t('pv.nur_mandant')} <a href={`#/steuern/${id}/pruefvermerk`}>{t('pv.festhalten')}</a></p>
        </section>
        {:else if app.meiner?.kind === 'teammitglied' && !app.meiner.freigabe_erlaubt}
        <section class="release">
          <Refusal {error} />
          <p>{t('freigabe.anfragen.zeile')}</p>
          {#if angefragt}<p class="note" role="status">{t('release.requested', { datum: datum(angefragt, true) })}</p>
          {:else}<div class="knopf"><button type="button" class="btn primary large" disabled={busy} onclick={anfragen}>{t('release.request')}</button></div>{/if}
        </section>
        {:else}
        <section class="release">
          <Refusal {error} />
          <label class="check big"><input type="checkbox" bind:checked={geprueft} /> <span>{t('fr.geprueft')}</span></label>
          <div class="knopf">
            <button type="button" class="btn primary large" disabled={!!fehlt || busy} onclick={freigeben}>{t(probe ? 'fr.eric.knopf.probe' : weg === 'eric' ? 'fr.eric.knopf' : 'fr.knopf')}</button>
            <p class="quiet" aria-live="polite" data-testid="fehlt">
              {#if fehlt}{fehlt.text}{#if fehlt.href} <a href={fehlt.href}>{t('schritt.steuernummer_fehlt')}</a>{/if}{:else}{t(probe ? 'fr.eric.danach.probe' : weg === 'eric' ? 'fr.eric.danach' : 'fr.danach')}{/if}
            </p>
          </div>
        </section>
        {/if}
      {/if}
    </main>
  {/if}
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
  .col h1 {
    margin: 0;
  }
  .head {
    display: grid;
    gap: var(--s1);
  }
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
    font-weight: var(--fw-semibold);
  }
  .vals {
    list-style: none;
    margin: 0;
    padding: 0;
    display: flex;
    flex-direction: column;
  }
  .vals li {
    display: grid;
    grid-template-columns: minmax(0, 1fr) auto;
    gap: var(--s4);
    align-items: baseline;
    min-height: 40px;
    padding: var(--s2) 0;
    border-bottom: var(--hairline);
  }
  .num {
    text-align: right;
    font-variant-numeric: tabular-nums;
    white-space: nowrap;
  }
  .vals .sum {
    border-bottom: 0;
    font-weight: var(--fw-bold);
    font-size: var(--fs-lg);
  }
  .hero {
    font-size: var(--fs-hero);
    font-weight: var(--fw-bold);
    line-height: var(--lh-tight);
  }
  .klein {
    font-size: var(--fs-xs);
  }
  .regeln li {
    display: flex;
    justify-content: space-between;
    gap: var(--s3);
    padding: var(--s1) 0;
    border-bottom: var(--hairline);
    font-size: var(--fs-sm);
  }
  .wege {
    border: 0;
    margin: 0;
    padding: 0;
    min-width: 0;
  }
  .opt {
    display: grid;
    grid-template-columns: auto minmax(0, auto) minmax(0, 1fr);
    gap: var(--s3);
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
  .opt .weg-zeile {
    text-align: right;
  }
  .release,
  .ticket-form {
    display: grid;
    gap: var(--s3);
  }
  .release .knopf {
    display: grid;
    justify-items: start;
    gap: var(--s2);
  }
  .release p,
  .ticket-form p {
    margin: 0;
  }
  .check.big {
    font-size: var(--fs-lg);
    font-weight: var(--fw-semibold);
  }
  .ticket {
    max-width: 360px;
  }
  .ok svg {
    display: block;
    fill: none;
    stroke: var(--accent);
    stroke-width: 2;
  }
  .ok path {
    stroke-width: 3;
  }
  /* phone: the one number first and large, the Kennzahlen as rows, checkbox and button stuck in
     thumb reach */
  @media (max-width: 760px) {
    .top {
      position: sticky;
      top: 0;
      z-index: 4;
      background: var(--bg);
      padding: var(--s1) var(--s4);
    }
    .col {
      padding: var(--s4) var(--s4) 0;
      gap: var(--s4);
    }
    .vals .sum {
      order: -1;
      grid-template-columns: minmax(0, 1fr);
      padding: 0 0 var(--s3);
      border-bottom: var(--hairline);
      color: var(--ink-2);
      font-size: var(--fs-md);
    }
    .vals .sum .num {
      text-align: left;
    }
    .vals .sum .hero {
      font-size: 2.5rem;
      color: var(--ink);
    }
    .opt {
      grid-template-columns: auto minmax(0, 1fr);
      padding: var(--s3);
      border: var(--hairline);
      border-radius: var(--r);
    }
    .opt .weg-zeile {
      grid-column: 2;
      text-align: left;
    }
    .release {
      position: sticky;
      bottom: 0;
      z-index: 3;
      gap: var(--s2);
      margin: 0 calc(-1 * var(--s4));
      padding: var(--s2) var(--s4) calc(var(--s3) + env(safe-area-inset-bottom));
      border-top: var(--hairline);
      background: var(--bg);
    }
    .check.big {
      font-size: var(--fs-md);
    }
    .release .knopf {
      justify-items: stretch;
    }
    .release .btn {
      width: 100%;
      min-height: 52px;
    }
    .release .quiet {
      text-align: center;
    }
  }
</style>
