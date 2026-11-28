<script lang="ts">
  // Konto > Unternehmen > Daten > Umstieg von anderer Software (prototype route
  // #/konto/unternehmen/umstieg/<schritt>, round v10c): seven steps, each a route with "Zurück" and
  // its one action. Every step is a Command (umstieg.*); the analysis is the query migration.analysis,
  // and applying needs a person (migration.apply, needs_human for programs).
  import { command, query, type QueryResult, type Schemas, type Warnung } from '../lib/api'
  import { t, datum, monat, lang } from '../lib/i18n.svelte'
  import { geld, ibanText, typedNumber } from '../lib/buch'
  import { canonicalNumber } from '../lib/number'
  import { go } from '../lib/router.svelte'
  import { toast } from '../lib/toast.svelte'
  import { heute } from '../lib/mandant'
  import type { Key } from '../lib/strings'
  import Sheet from '../lib/Sheet.svelte'
  import Confirm from '../lib/Confirm.svelte'
  import Refusal from '../lib/Refusal.svelte'
  import Warnungen from '../lib/Warnungen.svelte'

  let { schritt }: { schritt?: string } = $props()
  type Analyse = QueryResult<'migration.analysis'>
  const SCHRITTE = ['quelle', 'zeitpunkt', 'hochladen', 'salden', 'meldungen', 'anwenden', 'nacharbeit'] as const
  const QUELLEN = ['datev', 'lexoffice', 'lexware', 'sevdesk', 'andere'] as const
  const ARTEN = ['aktiv', 'passiv', 'eigenkapital', 'ertrag', 'aufwand', 'steuer'] as const
  const BASIS = '/konto/unternehmen/umstieg'
  const s = $derived((SCHRITTE as readonly string[]).includes(schritt ?? '') ? (schritt as (typeof SCHRITTE)[number]) : 'quelle')
  const i = $derived(SCHRITTE.indexOf(s))
  const zu = (x: string) => go(`${BASIS}/${x}`)

  let id = $state<string | null>(null)
  let a = $state<Analyse | null>(null)
  let error = $state<unknown>(null)
  let warnungen = $state<Warnung[]>([])
  let busy = $state(false)
  const antwort = $state<Record<string, { k: string; art: string; bez: string; netto: string; steuer: string; faellig: string }>>({})
  let schluessel = $state<{ schluessel: string; bezeichnung: string }[]>([])
  const jahr = Number(heute().slice(0, 4))
  const w = $state({ quelle: 'datev' as (typeof QUELLEN)[number], art: 'laufendes_jahr' as 'jahresbeginn' | 'laufendes_jahr', monat: Math.max(1, Number(heute().slice(5, 7)) - 1) })

  async function laden() {
    const l = (await query('migration.list', {})) as Schemas['UmstiegKurz'][]
    id = l.find((u) => u.state !== 'zurueckgenommen')?.umstieg_id ?? null
    a = id ? await query('migration.analysis', { umstieg_id: id }) : null
    // One answer form per Rückfrage, prepared here: the template only reads it.
    for (const q of a?.questions ?? []) antwort[q.kind + q.schluessel] ??= { k: '', art: 'aufwand', bez: '', netto: '', steuer: '', faellig: '' }
  }
  $effect(() => {
    laden().catch((e) => (error = e))
    query('steuerschluessel.valid', { date: heute() }).then((r) => (schluessel = r.entries), () => {})
  })

  async function tun(f: () => Promise<{ warnings?: Warnung[] } | unknown>, ok?: string) {
    busy = true
    error = null
    try {
      const r = (await f()) as { warnings?: Warnung[] }
      warnungen = r?.warnings ?? []
      await laden()
      if (ok) toast(ok)
      return true
    } catch (e) {
      error = e
      return false
    } finally {
      busy = false
    }
  }

  // ---- 2: when ----
  const beginn = $derived(w.art === 'jahresbeginn' ? `${jahr}-01-01` : `${jahr}-${String(w.monat + 1).padStart(2, '0')}-01`)
  async function anlegen() {
    if (id) return zu('hochladen')
    if (await tun(() => command('migration.create', { kind: w.art, start: beginn }))) zu('hochladen')
  }

  // ---- 3: upload ----
  const b64 = async (f: File) => {
    const b = new Uint8Array(await f.arrayBuffer())
    let x = ''
    for (let n = 0; n < b.length; n += 0x8000) x += String.fromCharCode(...b.subarray(n, n + 0x8000))
    return btoa(x)
  }
  /** A Summen- und Saldenliste as CSV: Konto and balance per line (German or English decimals). */
  const salden = (text: string) =>
    text
      .split(/\r?\n/)
      .map((l) => l.split(/[;,\t]/).map((x) => x.trim().replace(/^"|"$/g, '')))
      .filter((f) => /^\d{4,9}$/.test(f[0] ?? '') && f[1])
      .map((f) => ({ konto: f[0], saldo: f[1].includes(',') ? canonicalNumber(f[1], 'de') : f[1] }))
  async function dateien(e: Event) {
    const files = [...((e.currentTarget as HTMLInputElement).files ?? [])]
    await tun(async () => {
      let last: unknown = {}
      for (const f of files) {
        const kopf = new TextDecoder('windows-1252').decode((await f.slice(0, 8).arrayBuffer()) as ArrayBuffer)
        if (/^(﻿|ï»¿)?"?(EXTF|DTVF)/.test(kopf)) last = await command('migration.add_file', { umstieg_id: id!, name: f.name, content: await b64(f) })
        else last = await command('migration.set_balances', { umstieg_id: id!, kind: 'stichtag', salden: salden(await f.text()) as never })
      }
      return last
    })
  }
  let kundenart = $state('')
  const zusatz = (name: 'migration.add_contacts' | 'migration.add_beleg', extra: Record<string, string> = {}) => async (e: Event) => {
    const files = [...((e.currentTarget as HTMLInputElement).files ?? [])]
    await tun(async () => {
      // the warnings of every file (a Beleg already added under another name says so), not only the last
      const warnings: Warnung[] = []
      for (const f of files) warnings.push(...(((await command(name, { umstieg_id: id!, name: f.name, content: await b64(f), ...extra } as never)) as { warnings?: Warnung[] }).warnings ?? []))
      return { warnings }
    })
  }
  async function beantworten(q: Analyse['questions'][number]) {
    const x = antwort[q.kind + q.schluessel]
    if (q.kind === 'bu') await tun(() => command('migration.assign', { umstieg_id: id!, bu: q.schluessel, steuerschluessel: x.k || null }))
    else if (q.kind === 'konto_steuer') await tun(() => command('migration.assign', { umstieg_id: id!, konto: q.schluessel, steuerschluessel: x.k || null }))
    else if (q.kind === 'konto') await tun(() => command('migration.set_konto', { umstieg_id: id!, konto: q.schluessel, kind: x.art, name: x.bez }))
    else if (q.kind === 'due_date') await tun(() => command('migration.answer_row', { umstieg_id: id!, file: q.file!, zeile: q.zeile!, due_date: x.faellig || null }))
    else await tun(() => command('migration.answer_row', { umstieg_id: id!, file: q.file!, zeile: q.zeile!, nettokonto: x.netto || null, steuer: x.steuer ? typedNumber(x.steuer) : null }))
  }
  /** What a contacts file does not settle (a payment term): the partner is created without it. */
  /** The bank accounts applying sets on the new partners (#224): shown before the person applies. */
  const banken = $derived((a?.contacts ?? []).flatMap((k) => k.bank_details ?? []))
  const kontaktFragen = $derived((a?.contacts ?? []).flatMap((k) => k.questions ?? []).filter((q) => q.question !== 'rolle'))
  const fertigGeladen = $derived(!!a && a.files.length > 0 && a.questions.length === 0 && a.problems.length === 0)

  // ---- 4: balances ----
  const grund = $state<Record<string, string>>({})
  const abw = $derived(a?.salden.filter((z) => z.state !== 'gleich') ?? [])
  const offen = $derived(a?.offene_differenzen ?? 0)

  // ---- 5: Meldungen ----
  let erfassen = $state('')
  const ext = $state({ am: heute(), ticket: '', werte: '' })
  const werte = (x: string) =>
    Object.fromEntries(
      x
        .split(/[;\n]/)
        .map((p) => p.split('=').map((y) => y.trim()))
        .filter((p) => p[0] && p[1])
        .map(([k, v]) => [k, typedNumber(v)]),
    )
  async function melden(meldung: string, art: 'extern_abgegeben' | 'nicht_abgegeben') {
    const p = art === 'nicht_abgegeben' ? { umstieg_id: id!, meldung, answer: art } : { umstieg_id: id!, meldung, answer: art, transmitted_on: ext.am, transferticket: ext.ticket, werte: werte(ext.werte) }
    if (await tun(() => command('migration.answer_filing', p))) erfassen = ''
  }
  const fehlt = $derived(a?.meldungen.filter((m) => !m.answer).length ?? 0)
  const zeitraum = (m: string) => {
    const [, y, x] = m.split('-')
    return x.startsWith('Q') ? `${x}/${y}` : `${monat(Number(x))} ${y}`
  }

  // ---- 6: apply ----
  let frage = $state(false)
  let zurueckFrage = $state(false)
  const angewendet = $derived(a?.state === 'angewendet')
  async function anwenden() {
    const r = await command('migration.apply', { umstieg_id: id!, analyse_hash: a!.analyse_hash })
    warnungen = r.warnings ?? []
    await laden()
    toast(t('um.f.done'))
  }
  async function zuruecknehmen() {
    await command('migration.roll_back', { umstieg_id: id! })
    await laden()
    toast(t('um.f.undone'))
  }
</script>

<Sheet title={t('um.titel')} sub={t('um.line')} close="#/konto/unternehmen/daten" trail={[[t('konto.titel'), '#/konto/unternehmen'], [t('daten.titel'), '#/konto/unternehmen/daten']]} wide>
  <nav class="schritte" aria-label={t('um.schritte')}>
    <ol>
      {#each SCHRITTE as x, n (x)}
        <li><a href={`#${BASIS}/${x}`} aria-current={x === s ? 'step' : undefined} class:done={n < i}><span class="nr">{n < i ? '✓' : n + 1}</span> <span>{t(`um.s.${x}` as Key)}</span></a></li>
      {/each}
    </ol>
    <p class="quiet">{t('um.wo', { n: i + 1, m: SCHRITTE.length })}</p>
  </nav>

  <Warnungen warnungen={[...(a?.warnings ?? []), ...warnungen]} />
  <Refusal {error} />

  {#if i > 1 && !id}
    <p class="note">{t('um.erst')} <a href={`#${BASIS}/zeitpunkt`}>{t('um.s.zeitpunkt')}</a></p>
  {:else if s === 'quelle'}
    <section>
      <h3>{t('um.a.h')}</h3>
      <fieldset class="wahl">
        <legend class="sr">{t('um.a.h')}</legend>
        {#each QUELLEN as q (q)}
          <label class="karte" class:an={w.quelle === q}>
            <input type="radio" name="um-quelle" value={q} bind:group={w.quelle} />
            <span><strong>{t(`um.q.${q}` as Key)}</strong><br /><span class="quiet">{t(q === 'datev' ? 'um.q.datev.wie' : 'um.q.wie')}</span></span>
          </label>
        {/each}
      </fieldset>
      <p class="quiet">{t('um.a.dazu')}</p>
      <div class="fuss"><a class="btn" href="#/konto/unternehmen/daten">{t('um.zurueck')}</a><button class="btn primary" onclick={() => zu('zeitpunkt')}>{t('um.weiter')}</button></div>
    </section>
  {:else if s === 'zeitpunkt'}
    <section>
      <h3>{t('um.b.h')}</h3>
      {#if a}
        <p class="note">{t('um.b.laeuft', { date: datum(a.stichtag) })}</p>
      {:else}
        <fieldset class="wahl">
          <legend class="sr">{t('um.b.h')}</legend>
          <label class="karte" class:an={w.art === 'jahresbeginn'}><input type="radio" name="um-art" value="jahresbeginn" bind:group={w.art} /><span><strong>{t('um.b.beginn')}</strong><br /><span class="quiet">{t('um.b.beginn.line', { date: datum(`${jahr}-01-01`) })}</span></span></label>
          <label class="karte" class:an={w.art === 'laufendes_jahr'}><input type="radio" name="um-art" value="laufendes_jahr" bind:group={w.art} /><span><strong>{t('um.b.laufend')}</strong><br /><span class="quiet">{t('um.b.laufend.line')}</span></span></label>
        </fieldset>
        {#if w.art === 'laufendes_jahr'}
          <label class="field"><span title={t('um.b.monat.tip')}>{t('um.b.monat')}</span>
            <select bind:value={w.monat}>{#each Array.from({ length: 11 }, (_, n) => n + 1) as m (m)}<option value={m}>{monat(m)} {jahr}</option>{/each}</select>
          </label>
        {/if}
      {/if}
      <div class="fuss"><button class="btn" onclick={() => zu('quelle')}>{t('um.zurueck')}</button><button class="btn primary" disabled={busy} onclick={anlegen}>{t('um.weiter')}</button></div>
    </section>
  {:else if s === 'hochladen' && a}
    <section>
      <h3>{t('um.c.h')}</h3>
      <div class="drop">
        <p><strong>{t('um.c.drop')}</strong></p>
        <ul class="quiet"><li>{t('um.c.d.stapel')}</li><li>{t('um.c.d.susa')}</li></ul>
        <label class="btn primary">{t('um.c.waehlen')}<input class="sr" type="file" multiple accept=".csv,.txt" onchange={dateien} disabled={busy || angewendet} /></label>
        <p class="quiet">{t('um.c.d.extra')}</p>
        <div class="zusatz">
          <label class="btn">{t('um.c.kunden')}<input class="sr" type="file" accept=".csv,.txt" onchange={zusatz('migration.add_contacts', { role: 'kunde', ...(kundenart ? { kundenart } : {}) })} disabled={busy || angewendet} /></label>
          <label class="btn">{t('um.c.lieferanten')}<input class="sr" type="file" accept=".csv,.txt" onchange={zusatz('migration.add_contacts', { role: 'lieferant' })} disabled={busy || angewendet} /></label>
          <label class="btn">{t('um.c.datev')}<input class="sr" type="file" accept=".csv,.txt" onchange={zusatz('migration.add_contacts', kundenart ? { kundenart } : {})} disabled={busy || angewendet} /></label>
          <label class="btn">{t('um.c.belege.waehlen')}<input class="sr" type="file" multiple accept=".pdf,.png,.jpg,.jpeg,.xml,.zip" onchange={zusatz('migration.add_beleg')} disabled={busy || angewendet} /></label>
          <label>{t('um.c.kundenart')} <select bind:value={kundenart} disabled={busy || angewendet}><option value="">–</option><option value="unternehmer">{t('um.c.ka.unternehmer')}</option><option value="verbraucher">{t('um.c.ka.verbraucher')}</option></select></label>
        </div>
      </div>
      {#if a.files.length}
        <p class="state">{t('um.c.ok')}</p>
        <dl class="kv">
          <div><dt>{t('um.c.dateien')}</dt><dd><ul>{#each a.files as d (d.hash)}<li><span class="mono">{d.name}</span> {#if !angewendet}<button class="link-btn" onclick={() => tun(() => command('migration.remove_file', { umstieg_id: id!, hash: d.hash }))}>{t('um.c.entfernen')}</button>{/if}</li>{/each}</ul></dd></div>
          <div><dt>{t('um.c.zeitraum')}</dt><dd>{datum(a.files[0].von)} – {datum(a.files[a.files.length - 1].bis)}</dd></div>
          <div><dt>{t('um.c.buchungen')}</dt><dd>{a.buchungen}</dd></div>
          <div><dt>{t('um.c.kontenrahmen')}</dt><dd>{a.kontenrahmen}</dd></div>
          {#if a.neue_konten.length}<div><dt>{t('um.c.neue')}</dt><dd>{a.neue_konten.join(', ')}</dd></div>{/if}
          <div><dt>{t('um.c.susa')}</dt><dd>{a.salden.length ? t('um.c.susa.ok', { n: a.salden.filter((z) => z.alt !== null).length }) : t('um.c.susa.fehlt')}</dd></div>
          {#if a.contacts.length}<div><dt>{t('um.c.kontakte')}</dt><dd>{t('um.c.kontakte.v', { n: a.contacts_new, m: a.contacts_existing })}</dd></div>{/if}
          {#if kontaktFragen.length}<div data-testid="kontakt-fragen"><dt>{t('um.c.kontakte.fragen')}</dt><dd><ul>{#each kontaktFragen as q (q.konto + q.question)}<li>{lang() === 'de' ? q.de : q.en}</li>{/each}</ul><p class="small quiet">{t('um.c.kontakte.fragen.wo')}</p></dd></div>{/if}
          {#if a.belege.length}<div><dt>{t('um.c.belege')}</dt><dd>{t('um.c.belege.v', { n: a.belege_linked, m: a.belege_to_inbox })}</dd></div>{/if}
          {#if a.open_items}<div><dt>{t('um.c.op')}</dt><dd>{t('um.c.op.v', { n: a.open_items })}</dd></div>{/if}
        </dl>
      {/if}
      {#if a.questions.length}
        <h3>{t('um.c.fragen')}</h3>
        <p class="quiet">{t('um.c.fragen.line')}</p>
        <ul class="rows">
          {#each a.questions as q (q.kind + q.schluessel + (q.zeile ?? ''))}
            {@const x = antwort[q.kind + q.schluessel]}
            <li>
              <span>{q.file ? t('um.c.zeile', { datei: q.file, zeile: q.zeile ?? '' }) + ': ' : ''}{q.text}</span>
              <span class="antwort">
                {#if q.kind === 'bu' || q.kind === 'konto_steuer'}
                  <select aria-label={t('um.c.schluessel')} bind:value={x.k}><option value="">{t('um.c.ohne')}</option>{#each schluessel as k (k.schluessel)}<option value={k.schluessel}>{k.bezeichnung}</option>{/each}</select>
                {:else if q.kind === 'konto'}
                  <select aria-label={t('um.c.art')} bind:value={x.art}>{#each ARTEN as k (k)}<option value={k}>{t(`um.ka.${k}` as Key)}</option>{/each}</select>
                  <input class="input" aria-label={t('um.c.bezeichnung')} placeholder={t('um.c.bezeichnung')} bind:value={x.bez} />
                {:else if q.kind === 'due_date'}
                  <input class="input" type="date" aria-label={t('um.c.faellig')} bind:value={x.faellig} />
                {:else}
                  <input class="input" aria-label={t('um.c.nettokonto')} placeholder={t('um.c.nettokonto')} bind:value={x.netto} />
                  <input class="input" inputmode="decimal" aria-label={t('um.c.steuer')} placeholder={t('um.c.steuer')} bind:value={x.steuer} />
                {/if}
                <button class="btn" disabled={busy} onclick={() => beantworten(q)}>{t('um.c.speichern')}</button>
              </span>
            </li>
          {/each}
        </ul>
      {/if}
      {#if a.problems.length}
        <h3>{t('um.c.probleme')}</h3>
        <ul class="rows">{#each a.problems as p, n (n)}<li><span>{p.zeile ? t('um.c.zeile', { datei: p.file, zeile: p.zeile }) + ': ' : ''}{p.text}</span><span class="quiet">{p.next_step}</span></li>{/each}</ul>
      {/if}
      <div class="fuss"><button class="btn" onclick={() => zu('zeitpunkt')}>{t('um.zurueck')}</button><button class="btn primary" disabled={!fertigGeladen} onclick={() => zu('salden')}>{t('um.weiter')}</button></div>
    </section>
  {:else if s === 'salden' && a}
    <section>
      <h3>{t('um.d.h')}</h3>
      <p class="quiet">{t('um.d.line', { date: datum(a.stichtag) })}</p>
      <div class="tbl" role="table" aria-label={t('um.d.h')}>
        <div class="tr th" role="row"><span role="columnheader">{t('um.d.konto')}</span><span role="columnheader" class="num">{t('um.d.alt')}</span><span role="columnheader" class="num">{t('um.d.neu')}</span><span role="columnheader" class="num">{t('um.d.diff')}</span><span role="columnheader">{t('um.d.stand')}</span></div>
        {#each a.salden as z (z.konto)}
          <div class="tr" class:abw={z.state !== 'gleich'} role="row">
            <span role="cell"><span class="mono">{z.konto}</span> {z.name ?? ''}</span>
            <span role="cell" class="num" data-label={t('um.d.alt')}>{z.alt === null ? '–' : geld(z.alt)}</span>
            <span role="cell" class="num" data-label={t('um.d.neu')}>{geld(z.neu)}</span>
            <span role="cell" class="num" data-label={t('um.d.diff')}>{z.state === 'gleich' ? '–' : geld(z.difference)}</span>
            <span role="cell">
              {#if z.state === 'gleich'}<span class="state">{t('um.d.stimmt')}</span>
              {:else if z.state === 'akzeptiert'}<span class="state">{t('um.d.akzeptiert')}: {z.rationale}</span>
              {:else}
                <span class="state attn">{t('um.d.weicht')}</span>
                <span class="grund"><input class="input" aria-label={t('um.d.grund', { konto: z.konto })} placeholder={t('um.d.grund.ph')} bind:value={grund[z.konto]} /><button class="btn" disabled={busy || !grund[z.konto]?.trim()} onclick={() => tun(() => command('migration.accept_difference', { umstieg_id: id!, konto: z.konto, rationale: grund[z.konto].trim() }))}>{t('um.d.akzeptieren')}</button></span>
              {/if}
            </span>
          </div>
        {/each}
      </div>
      <p class="note" class:attn={offen > 0}>{offen ? t('um.d.offen', { n: offen }) : abw.length ? t('um.d.fertig') : t('um.d.gleich')} {t('um.d.audit')}</p>
      <div class="fuss"><button class="btn" onclick={() => zu('hochladen')}>{t('um.zurueck')}</button><button class="btn primary" disabled={offen > 0 || !a.salden.length} onclick={() => zu('meldungen')}>{t('um.weiter')}</button></div>
    </section>
  {:else if s === 'meldungen' && a}
    <section>
      <h3>{t('um.e.h')}</h3>
      {#if !a.meldungen.length}
        <p class="note">{t('um.e.keine')}</p>
      {:else}
        <p class="quiet">{t('um.e.line', { date: datum(a.stichtag) })}</p>
        <div class="tbl" role="table" aria-label={t('um.e.h')}>
          <div class="tr th" role="row"><span role="columnheader">{t('um.e.zeitraum')}</span><span role="columnheader" class="num">{t('um.e.ust')}</span><span role="columnheader" class="num">{t('um.e.vst')}</span><span role="columnheader">{t('um.d.stand')}</span></div>
          {#each a.meldungen as m (m.meldung)}
            <div class="tr" role="row">
              <span role="cell">{zeitraum(m.meldung)}</span>
              <span role="cell" class="num">{geld(m.umsatzsteuer)}</span>
              <span role="cell" class="num">{geld(m.vorsteuer)}</span>
              <span role="cell">
                {#if m.answer}
                  <span class="state">{t(m.answer === 'nicht_abgegeben' ? 'um.e.nicht' : m.answer === 'bereits_erfasst' ? 'um.e.erfasst' : 'um.e.extern')}</span>
                {:else if erfassen === m.meldung}
                  <span class="extern">
                    <label class="field"><span>{t('um.e.am')}</span><input type="date" bind:value={ext.am} /></label>
                    <label class="field"><span>{t('um.e.ticket')}</span><input class="input" bind:value={ext.ticket} /></label>
                    <label class="field"><span>{t('um.e.werte')}</span><input class="input" placeholder={t('um.e.werte.ph')} bind:value={ext.werte} /></label>
                    <button class="btn primary" disabled={busy || !ext.ticket.trim()} onclick={() => melden(m.meldung, 'extern_abgegeben')}>{t('um.c.speichern')}</button>
                  </span>
                {:else}
                  <button class="btn" onclick={() => (erfassen = m.meldung)}>{t('um.e.extern')}</button>
                  <button class="btn" disabled={busy} onclick={() => melden(m.meldung, 'nicht_abgegeben')}>{t('um.e.nicht')}</button>
                {/if}
              </span>
            </div>
          {/each}
        </div>
        <p class="quiet">{t('um.e.fuss')}</p>
        <p class="note" class:attn={fehlt > 0}>{fehlt ? t('um.e.offen', { n: fehlt }) : t('um.e.fertig')}</p>
      {/if}
      <div class="fuss"><button class="btn" onclick={() => zu('salden')}>{t('um.zurueck')}</button><button class="btn primary" disabled={fehlt > 0} onclick={() => zu('anwenden')}>{t('um.weiter')}</button></div>
    </section>
  {:else if s === 'anwenden' && a}
    <section>
      <h3>{t(angewendet ? 'um.f.h.done' : 'um.f.h')}</h3>
      <dl class="kv">
        <div><dt>{t('um.f.stichtag')}</dt><dd>{t(a.kind === 'jahresbeginn' ? 'um.b.beginn' : 'um.b.laufend')}, {datum(a.stichtag)}</dd></div>
        <div><dt>{t('um.c.buchungen')}</dt><dd>{a.buchungen}</dd></div>
        <div><dt>{t('um.f.abw')}</dt><dd>{abw.length ? t('um.f.abw.v', { n: abw.length, m: abw.length - offen }) : t('um.d.gleich')}</dd></div>
        {#if a.contacts.length}<div><dt>{t('um.c.kontakte')}</dt><dd>{t('um.c.kontakte.v', { n: a.contacts_new, m: a.contacts_existing })}</dd></div>{/if}
        {#if banken.length}<div data-testid="um-banken"><dt>{t('um.c.banken')}</dt><dd>{#each banken as b, i (i)}<div>{b.number} {b.name}: <span class="mono">{ibanText(b.iban)}{b.bic ? ` · ${b.bic}` : ''}</span></div>{/each}</dd></div>{/if}
        {#if a.belege.length}<div><dt>{t('um.c.belege')}</dt><dd>{t('um.c.belege.v', { n: a.belege_linked, m: a.belege_to_inbox })}</dd></div>{/if}
          {#if a.open_items}<div><dt>{t('um.c.op')}</dt><dd>{t('um.c.op.v', { n: a.open_items })}</dd></div>{/if}
        <div><dt>{t('um.f.meldungen')}</dt><dd>{a.meldungen.map((m) => `${zeitraum(m.meldung)}: ${m.answer ? t(m.answer === 'nicht_abgegeben' ? 'um.e.nicht' : m.answer === 'bereits_erfasst' ? 'um.e.erfasst' : 'um.e.extern') : '–'}`).join(' · ') || '–'}</dd></div>
      </dl>
      {#if angewendet}
        <p class="note ok"><strong>{t('um.f.ergebnis', { n: a.buchungen })}</strong></p>
        <p class="quiet">{t('um.f.undo.line1')} <button class="link-btn" onclick={() => (zurueckFrage = true)}>{t('um.f.undo')}</button></p>
      {:else if !a.ready}
        <p class="note attn">{t('um.f.fehlt')} {#if a.questions.length || a.problems.length}<a href={`#${BASIS}/hochladen`}>{t('um.s.hochladen')}</a>{/if} {#if offen || !a.salden.length}<a href={`#${BASIS}/salden`}>{t('um.s.salden')}</a>{/if} {#if fehlt}<a href={`#${BASIS}/meldungen`}>{t('um.s.meldungen')}</a>{/if}</p>
      {:else}
        <p class="note">{t('um.f.line')}</p>
      {/if}
      <p class="quiet">{t('um.f.api')}</p>
      <div class="fuss"><button class="btn" onclick={() => zu('meldungen')}>{t('um.zurueck')}</button>
        {#if angewendet}<button class="btn primary" onclick={() => zu('nacharbeit')}>{t('um.f.weiter')}</button>{:else}<button class="btn primary" disabled={!a.ready} onclick={() => (frage = true)}>{t('um.f.do')}</button>{/if}
      </div>
    </section>
    <Confirm bind:open={frage} title={t('um.f.q')} action={t('um.f.do')} onconfirm={anwenden}><p>{t('um.f.q.line', { n: a.buchungen, date: datum(a.stichtag) })}</p></Confirm>
    <Confirm bind:open={zurueckFrage} title={t('um.f.undo.q')} action={t('um.f.undo')} onconfirm={zuruecknehmen}><p>{t('um.f.undo.line')}</p></Confirm>
  {:else if s === 'nacharbeit' && a}
    <section>
      <h3>{t('um.g.h')}</h3>
      <p class="quiet">{t('um.g.line')}</p>
      <ul class="rows checkliste">
        {#each a.checklist as p (p.punkt)}
          <li>
            <span><strong>{t(`um.g.${p.punkt}` as Key)}</strong></span>
            <span class="state">{t(p.state === 'erledigt' ? 'um.g.erledigt' : p.state === 'spaeter' ? 'um.g.spaeter' : 'um.g.offen')}</span>
            <span class="antwort">
              <a class="btn" href={p.link}>{t('um.g.oeffnen')}</a>
              {#if p.state !== 'erledigt'}<button class="btn" disabled={busy} onclick={() => tun(() => command('migration.set_checklist', { umstieg_id: id!, punkt: p.punkt, state: 'erledigt' }))}>{t('um.g.erledigt.do')}</button>{/if}
              {#if p.state === 'offen'}<button class="btn" disabled={busy} onclick={() => tun(() => command('migration.set_checklist', { umstieg_id: id!, punkt: p.punkt, state: 'spaeter' }))}>{t('um.g.spaeter')}</button>{/if}
            </span>
          </li>
        {/each}
      </ul>
      <p class="note">{t('um.g.behalte')}</p>
      <div class="fuss"><button class="btn" onclick={() => zu('anwenden')}>{t('um.zurueck')}</button><a class="btn primary" href="#/startseite">{t('um.g.fertig')}</a></div>
    </section>
  {/if}
</Sheet>

<style>
  section {
    display: grid;
    gap: var(--s3, 12px);
  }
  .schritte ol {
    display: flex;
    flex-wrap: wrap;
    gap: 8px 16px;
    list-style: none;
    padding: 0;
    margin: 0 0 8px;
  }
  .schritte a {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    min-height: 32px;
    text-decoration: none;
    color: inherit;
  }
  .schritte .nr {
    display: grid;
    place-items: center;
    width: 22px;
    height: 22px;
    border: 1.5px solid currentColor;
    border-radius: 50%;
    font-size: 12px;
  }
  .schritte a[aria-current] .nr {
    background: var(--ink, #111);
    color: #fff;
  }
  .wahl {
    display: grid;
    gap: 8px;
    border: 0;
    padding: 0;
    margin: 0;
    min-width: 0;
  }
  .karte {
    display: flex;
    gap: 8px;
    padding: 10px 14px;
    border: 1px solid var(--line, #ddd);
    border-radius: 8px;
  }
  .karte.an {
    border-color: var(--accent, #0a7);
  }
  .drop {
    border: 1px dashed var(--line, #ccc);
    border-radius: 8px;
    padding: 16px;
  }
  .zusatz {
    display: flex;
    flex-wrap: wrap;
    gap: 8px;
  }
  .fuss {
    display: flex;
    justify-content: space-between;
    gap: 8px;
    flex-wrap: wrap;
    margin-top: 8px;
  }
  .tbl .tr {
    display: grid;
    grid-template-columns: 2fr 1fr 1fr 1fr 2fr;
    gap: 8px;
    padding: 6px 0;
    border-bottom: 1px solid var(--line, #eee);
    align-items: center;
  }
  .tbl .th {
    font-weight: 600;
  }
  .num {
    text-align: right;
    font-variant-numeric: tabular-nums;
  }
  .grund,
  .antwort,
  .extern {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
    align-items: center;
  }
  .rows {
    list-style: none;
    padding: 0;
    display: grid;
    gap: 8px;
  }
  .rows li {
    display: flex;
    flex-wrap: wrap;
    justify-content: space-between;
    gap: 8px;
    border-bottom: 1px solid var(--line, #eee);
    padding-bottom: 8px;
  }
  .checkliste li {
    display: grid;
    grid-template-columns: 1fr 5rem auto;
    align-items: center;
  }
  .sr {
    position: absolute;
    width: 1px;
    height: 1px;
    overflow: hidden;
    clip: rect(0 0 0 0);
  }
  @media (max-width: 640px) {
    .tbl .tr {
      grid-template-columns: 1fr 1fr;
    }
    .tbl .tr > :first-child,
    .tbl .tr > :last-child {
      grid-column: 1 / -1;
    }
    .checkliste li {
      grid-template-columns: 1fr auto;
    }
    .checkliste li .antwort {
      grid-column: 1 / -1;
    }
    .tbl .th {
      display: none;
    }
    .tbl .tr > [data-label]::before {
      content: attr(data-label) ': ';
      font-weight: 400;
      color: var(--ink-2, #555);
    }
  }
</style>
