<script lang="ts">
  // Konto > Unternehmen > Daten > Umstieg von anderer Software (prototype route
  // #/konto/unternehmen/umstieg/<schritt>, round v10c): seven steps, each a route with "Zurück" and
  // its one action. Every step is a Command (umstieg.*); the analysis is the query umstieg.analyse,
  // and applying needs a person (umstieg.anwenden, needs_human for programs).
  import { command, query, type Schemas, type Warnung } from '../lib/api'
  import { t, datum, monat } from '../lib/i18n.svelte'
  import { geld } from '../lib/buch'
  import { go } from '../lib/router.svelte'
  import { toast } from '../lib/toast.svelte'
  import { heute } from '../lib/mandant'
  import type { Key } from '../lib/strings'
  import Sheet from '../lib/Sheet.svelte'
  import Confirm from '../lib/Confirm.svelte'
  import Refusal from '../lib/Refusal.svelte'
  import Warnungen from '../lib/Warnungen.svelte'

  let { schritt }: { schritt?: string } = $props()
  type Analyse = Schemas['Analyse']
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
  const antwort = $state<Record<string, { k: string; art: string; bez: string; netto: string; steuer: string }>>({})
  let schluessel = $state<{ schluessel: string; bezeichnung: string }[]>([])
  const jahr = Number(heute().slice(0, 4))
  const w = $state({ quelle: 'datev' as (typeof QUELLEN)[number], art: 'laufendes_jahr' as 'jahresbeginn' | 'laufendes_jahr', monat: Math.max(1, Number(heute().slice(5, 7)) - 1) })

  async function laden() {
    const l = (await query('umstieg.liste', {})) as Schemas['UmstiegKurz'][]
    id = l.find((u) => u.zustand !== 'zurueckgenommen')?.umstieg_id ?? null
    a = id ? await query('umstieg.analyse', { umstieg_id: id }) : null
    // One answer form per Rückfrage, prepared here: the template only reads it.
    for (const q of a?.rueckfragen ?? []) antwort[q.art + q.schluessel] ??= { k: '', art: 'aufwand', bez: '', netto: '', steuer: '' }
  }
  $effect(() => {
    laden().catch((e) => (error = e))
    query('steuerschluessel.gueltig', { datum: heute() }).then((r) => (schluessel = (r as unknown as { eintraege: { schluessel: string; bezeichnung: string }[] }).eintraege), () => {})
  })

  async function tun(f: () => Promise<{ warnungen?: Warnung[] } | unknown>, ok?: string) {
    busy = true
    error = null
    try {
      const r = (await f()) as { warnungen?: Warnung[] }
      warnungen = r?.warnungen ?? []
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
    if (await tun(() => command('umstieg.anlegen', { art: w.art, beginn }))) zu('hochladen')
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
      .map((f) => ({ konto: f[0], saldo: f[1].includes(',') ? f[1].replace(/\./g, '').replace(',', '.') : f[1] }))
  async function dateien(e: Event) {
    const files = [...((e.currentTarget as HTMLInputElement).files ?? [])]
    await tun(async () => {
      let last: unknown = {}
      for (const f of files) {
        const kopf = new TextDecoder('windows-1252').decode((await f.slice(0, 8).arrayBuffer()) as ArrayBuffer)
        if (/^(﻿|ï»¿)?"?(EXTF|DTVF)/.test(kopf)) last = await command('umstieg.datei_hinzufuegen', { umstieg_id: id!, name: f.name, inhalt: await b64(f) })
        else last = await command('umstieg.salden_setzen', { umstieg_id: id!, art: 'stichtag', salden: salden(await f.text()) as never })
      }
      return last
    })
  }
  async function beantworten(q: Analyse['rueckfragen'][number]) {
    const x = antwort[q.art + q.schluessel]
    if (q.art === 'bu') await tun(() => command('umstieg.zuordnen', { umstieg_id: id!, bu: q.schluessel, steuerschluessel: x.k || null } as never))
    else if (q.art === 'konto_steuer') await tun(() => command('umstieg.zuordnen', { umstieg_id: id!, konto: q.schluessel, steuerschluessel: x.k || null } as never))
    else if (q.art === 'konto') await tun(() => command('umstieg.konto_festlegen', { umstieg_id: id!, konto: q.schluessel, art: x.art, bezeichnung: x.bez }))
    else await tun(() => command('umstieg.zeile_beantworten', { umstieg_id: id!, datei: q.datei!, zeile: q.zeile!, nettokonto: x.netto || null, steuer: x.steuer ? x.steuer.replace(',', '.') : null } as never))
  }
  const fertigGeladen = $derived(!!a && a.dateien.length > 0 && a.rueckfragen.length === 0 && a.probleme.length === 0)

  // ---- 4: balances ----
  const grund = $state<Record<string, string>>({})
  const abw = $derived(a?.salden.filter((z) => z.zustand !== 'gleich') ?? [])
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
        .map(([k, v]) => [k, v.includes(',') ? v.replace(/\./g, '').replace(',', '.') : v]),
    )
  async function melden(meldung: string, art: 'extern_abgegeben' | 'nicht_abgegeben') {
    const p = art === 'nicht_abgegeben' ? { umstieg_id: id!, meldung, antwort: art } : { umstieg_id: id!, meldung, antwort: art, uebermittelt_am: ext.am, transferticket: ext.ticket, werte: werte(ext.werte) }
    if (await tun(() => command('umstieg.meldung_beantworten', p))) erfassen = ''
  }
  const fehlt = $derived(a?.meldungen.filter((m) => !m.antwort).length ?? 0)
  const zeitraum = (m: string) => {
    const [, y, x] = m.split('-')
    return x.startsWith('Q') ? `${x}/${y}` : `${monat(Number(x))} ${y}`
  }

  // ---- 6: apply ----
  let frage = $state(false)
  let zurueckFrage = $state(false)
  const angewendet = $derived(a?.zustand === 'angewendet')
  async function anwenden() {
    const r = await command('umstieg.anwenden', { umstieg_id: id!, analyse_hash: a!.analyse_hash })
    warnungen = r.warnungen ?? []
    await laden()
    toast(t('um.f.done'))
  }
  async function zuruecknehmen() {
    await command('umstieg.zuruecknehmen', { umstieg_id: id! })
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

  <Warnungen {warnungen} />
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
      </div>
      {#if a.dateien.length}
        <p class="state">{t('um.c.ok')}</p>
        <dl class="kv">
          <div><dt>{t('um.c.dateien')}</dt><dd><ul>{#each a.dateien as d (d.hash)}<li><span class="mono">{d.name}</span> {#if !angewendet}<button class="link" onclick={() => tun(() => command('umstieg.datei_entfernen', { umstieg_id: id!, hash: d.hash }))}>{t('um.c.entfernen')}</button>{/if}</li>{/each}</ul></dd></div>
          <div><dt>{t('um.c.zeitraum')}</dt><dd>{datum(a.dateien[0].von)} – {datum(a.dateien[a.dateien.length - 1].bis)}</dd></div>
          <div><dt>{t('um.c.buchungen')}</dt><dd>{a.buchungen}</dd></div>
          <div><dt>{t('um.c.kontenrahmen')}</dt><dd>{a.kontenrahmen}</dd></div>
          {#if a.neue_konten.length}<div><dt>{t('um.c.neue')}</dt><dd>{a.neue_konten.join(', ')}</dd></div>{/if}
          <div><dt>{t('um.c.susa')}</dt><dd>{a.salden.length ? t('um.c.susa.ok', { n: a.salden.filter((z) => z.alt !== null).length }) : t('um.c.susa.fehlt')}</dd></div>
        </dl>
      {/if}
      {#if a.rueckfragen.length}
        <h3>{t('um.c.fragen')}</h3>
        <p class="quiet">{t('um.c.fragen.line')}</p>
        <ul class="rows">
          {#each a.rueckfragen as q (q.art + q.schluessel + (q.zeile ?? ''))}
            {@const x = antwort[q.art + q.schluessel]}
            <li>
              <span>{q.datei ? t('um.c.zeile', { datei: q.datei, zeile: q.zeile ?? '' }) + ': ' : ''}{q.text}</span>
              <span class="antwort">
                {#if q.art === 'bu' || q.art === 'konto_steuer'}
                  <select aria-label={t('um.c.schluessel')} bind:value={x.k}><option value="">{t('um.c.ohne')}</option>{#each schluessel as k (k.schluessel)}<option value={k.schluessel}>{k.bezeichnung}</option>{/each}</select>
                {:else if q.art === 'konto'}
                  <select aria-label={t('um.c.art')} bind:value={x.art}>{#each ARTEN as k (k)}<option value={k}>{t(`um.ka.${k}` as Key)}</option>{/each}</select>
                  <input class="input" aria-label={t('um.c.bezeichnung')} placeholder={t('um.c.bezeichnung')} bind:value={x.bez} />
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
      {#if a.probleme.length}
        <h3>{t('um.c.probleme')}</h3>
        <ul class="rows">{#each a.probleme as p, n (n)}<li><span>{p.zeile ? t('um.c.zeile', { datei: p.datei, zeile: p.zeile }) + ': ' : ''}{p.text}</span><span class="quiet">{p.naechster_schritt}</span></li>{/each}</ul>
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
          <div class="tr" class:abw={z.zustand !== 'gleich'} role="row">
            <span role="cell"><span class="mono">{z.konto}</span> {z.bezeichnung ?? ''}</span>
            <span role="cell" class="num" data-label={t('um.d.alt')}>{z.alt === null ? '–' : geld(z.alt)}</span>
            <span role="cell" class="num" data-label={t('um.d.neu')}>{geld(z.neu)}</span>
            <span role="cell" class="num" data-label={t('um.d.diff')}>{z.zustand === 'gleich' ? '–' : geld(z.differenz)}</span>
            <span role="cell">
              {#if z.zustand === 'gleich'}<span class="state">{t('um.d.stimmt')}</span>
              {:else if z.zustand === 'akzeptiert'}<span class="state">{t('um.d.akzeptiert')}: {z.begruendung}</span>
              {:else}
                <span class="state attn">{t('um.d.weicht')}</span>
                <span class="grund"><input class="input" aria-label={t('um.d.grund', { konto: z.konto })} placeholder={t('um.d.grund.ph')} bind:value={grund[z.konto]} /><button class="btn" disabled={busy || !grund[z.konto]?.trim()} onclick={() => tun(() => command('umstieg.differenz_akzeptieren', { umstieg_id: id!, konto: z.konto, begruendung: grund[z.konto].trim() }))}>{t('um.d.akzeptieren')}</button></span>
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
                {#if m.antwort}
                  <span class="state">{t(m.antwort === 'nicht_abgegeben' ? 'um.e.nicht' : m.antwort === 'bereits_erfasst' ? 'um.e.erfasst' : 'um.e.extern')}</span>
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
        <div><dt>{t('um.f.stichtag')}</dt><dd>{t(a.art === 'jahresbeginn' ? 'um.b.beginn' : 'um.b.laufend')}, {datum(a.stichtag)}</dd></div>
        <div><dt>{t('um.c.buchungen')}</dt><dd>{a.buchungen}</dd></div>
        <div><dt>{t('um.f.abw')}</dt><dd>{abw.length ? t('um.f.abw.v', { n: abw.length, m: abw.length - offen }) : t('um.d.gleich')}</dd></div>
        <div><dt>{t('um.f.meldungen')}</dt><dd>{a.meldungen.map((m) => `${zeitraum(m.meldung)}: ${m.antwort ? t(m.antwort === 'nicht_abgegeben' ? 'um.e.nicht' : m.antwort === 'bereits_erfasst' ? 'um.e.erfasst' : 'um.e.extern') : '–'}`).join(' · ') || '–'}</dd></div>
      </dl>
      {#if angewendet}
        <p class="note ok"><strong>{t('um.f.ergebnis', { n: a.buchungen })}</strong></p>
        <p class="quiet">{t('um.f.undo.line1')} <button class="link" onclick={() => (zurueckFrage = true)}>{t('um.f.undo')}</button></p>
      {:else if !a.bereit}
        <p class="note attn">{t('um.f.fehlt')} {#if a.rueckfragen.length || a.probleme.length}<a href={`#${BASIS}/hochladen`}>{t('um.s.hochladen')}</a>{/if} {#if offen || !a.salden.length}<a href={`#${BASIS}/salden`}>{t('um.s.salden')}</a>{/if} {#if fehlt}<a href={`#${BASIS}/meldungen`}>{t('um.s.meldungen')}</a>{/if}</p>
      {:else}
        <p class="note">{t('um.f.line')}</p>
      {/if}
      <p class="quiet">{t('um.f.api')}</p>
      <div class="fuss"><button class="btn" onclick={() => zu('meldungen')}>{t('um.zurueck')}</button>
        {#if angewendet}<button class="btn primary" onclick={() => zu('nacharbeit')}>{t('um.f.weiter')}</button>{:else}<button class="btn primary" disabled={!a.bereit} onclick={() => (frage = true)}>{t('um.f.do')}</button>{/if}
      </div>
    </section>
    <Confirm bind:open={frage} title={t('um.f.q')} action={t('um.f.do')} onconfirm={anwenden}><p>{t('um.f.q.line', { n: a.buchungen, date: datum(a.stichtag) })}</p></Confirm>
    <Confirm bind:open={zurueckFrage} title={t('um.f.undo.q')} action={t('um.f.undo')} onconfirm={zuruecknehmen}><p>{t('um.f.undo.line')}</p></Confirm>
  {:else if s === 'nacharbeit' && a}
    <section>
      <h3>{t('um.g.h')}</h3>
      <p class="quiet">{t('um.g.line')}</p>
      <ul class="rows checkliste">
        {#each a.checkliste as p (p.punkt)}
          <li>
            <span><strong>{t(`um.g.${p.punkt}` as Key)}</strong></span>
            <span class="state">{t(p.zustand === 'erledigt' ? 'um.g.erledigt' : p.zustand === 'spaeter' ? 'um.g.spaeter' : 'um.g.offen')}</span>
            <span class="antwort">
              <a class="btn" href={p.link}>{t('um.g.oeffnen')}</a>
              {#if p.zustand !== 'erledigt'}<button class="btn" disabled={busy} onclick={() => tun(() => command('umstieg.checkliste_setzen', { umstieg_id: id!, punkt: p.punkt, zustand: 'erledigt' }))}>{t('um.g.erledigt.do')}</button>{/if}
              {#if p.zustand === 'offen'}<button class="btn" disabled={busy} onclick={() => tun(() => command('umstieg.checkliste_setzen', { umstieg_id: id!, punkt: p.punkt, zustand: 'spaeter' }))}>{t('um.g.spaeter')}</button>{/if}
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
