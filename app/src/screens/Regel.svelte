<script lang="ts">
  // A Regel as a sheet: the building blocks (Wenn, Bedingung, Dann) and the same Regel as JSON, the
  // test run against the Events of the last 90 days, the switch to pause it, and every Command it
  // issued. A Buchung in that list is corrected one at a time with the normal Korrektur or Storno.
  import { command, query, type QueryResult, type Schemas, type Warnung } from '../lib/api'
  import { t, datum } from '../lib/i18n.svelte'
  import { go, seg } from '../lib/router.svelte'
  import { geld } from '../lib/buch'
  import Ruecknahme from './Ruecknahme.svelte'
  import type { Key } from '../lib/strings'
  import { tip } from '../lib/tip'
  import { toast } from '../lib/toast.svelte'
  import { dorthin } from '../lib/buch'
  import Sheet from '../lib/Sheet.svelte'
  import Refusal from '../lib/Refusal.svelte'
  import Warnungen from '../lib/Warnungen.svelte'

  let { id, geaendert }: { id: string; geaendert: () => void } = $props()
  type Daten = Schemas['RegelDaten']
  type Leaf = { feld: string; op: string; wert: string }
  const basis = '#/konto/automatisierung'
  const trail: [string, string][] = [[t('konto.titel'), '#/konto'], [t('konto.tab.automatisierung'), basis]]
  const OPS: Record<string, string[]> = {
    text: ['gleich', 'ungleich', 'enthaelt', 'beginnt_mit', 'eines_von'],
    betrag: ['gleich', 'ungleich', 'kleiner', 'kleiner_gleich', 'groesser', 'groesser_gleich'],
    datum: ['gleich', 'ungleich', 'kleiner', 'kleiner_gleich', 'groesser', 'groesser_gleich'],
    id: ['gleich', 'ungleich', 'eines_von'],
  }
  const VORSCHLAEGE: Record<string, string> = { kontierungsregel: 'buchung.erfassen', automatisierung: 'bankumsaetze.passende_zuordnen', webhook_aktion: 'webhook.senden' }

  let regel = $state<Schemas['Automatisierungsregel'] | null>(null)
  let typen = $state<Schemas['TypInfo'][]>([])
  let error = $state<unknown>(null)
  let warnungen = $state<Warnung[]>([])
  let busy = $state(false)

  // the form
  let name = $state('')
  let art = $state<Daten['art']>('automatisierung')
  let ausloeser = $state('')
  let leaves = $state<Leaf[]>([])
  /** A condition that is not a flat "alle" of comparisons is edited as JSON. */
  let bedingungJson = $state<string | null>(null)
  let befehl = $state('')
  let payload = $state('{}')

  const flach = (b: Schemas['Bedingung'] | null | undefined): Leaf[] | null => {
    if (!b) return []
    const leaf = (x: unknown): Leaf | null => {
      const l = x as { feld?: string; op?: string; wert?: unknown }
      // An amount reads as written in German ("119,00"); `wertVon` turns it back.
      const w = Array.isArray(l.wert) ? l.wert.join(', ') : String(l.wert ?? '')
      return l.feld && l.op ? { feld: l.feld, op: l.op, wert: /^-?\d+\.\d{2}$/.test(w) ? w.replace('.', ',') : w } : null
    }
    if ('alle' in b) {
      const ls = b.alle.map(leaf)
      return ls.every(Boolean) ? (ls as Leaf[]) : null
    }
    const l = leaf(b)
    return l ? [l] : null
  }
  function fuellen(d: Daten) {
    name = d.name
    art = d.art
    ausloeser = d.ausloeser
    const f = flach(d.bedingung)
    leaves = f ?? []
    bedingungJson = f ? null : JSON.stringify(d.bedingung, null, 2)
    befehl = d.aktion.command
    payload = JSON.stringify(d.aktion.payload ?? {}, null, 2)
  }

  query('ereignis.typen', {}).then((x) => {
    typen = x
    if (!ausloeser && id === 'neu') ausloeser = x[0]?.typ ?? ''
  })
  const laden = () =>
    query('regel.lesen', { regel_id: id }).then(
      (r) => ((regel = r), fuellen(r)),
      (e) => (error = e),
    )
  const beginnen = () => (id === 'neu' ? (befehl = VORSCHLAEGE.automatisierung) : laden())
  beginnen()

  const typ = $derived(typen.find((x) => x.typ === ausloeser))
  const feldTyp = (f: string) => typ?.felder.find((x) => x.name === f)?.typ ?? 'text'
  const wertVon = (l: Leaf): unknown => {
    if (l.op === 'eines_von') return l.wert.split(',').map((x) => x.trim()).filter(Boolean)
    if (feldTyp(l.feld) === 'betrag' && l.wert.includes(',')) return l.wert.trim().replace(/\./g, '').replace(',', '.')
    return l.wert.trim()
  }
  /** The Regel as it stands in the editor; a JSON error is shown, not sent. */
  const entwurf = $derived.by((): { daten: Daten | null; fehler: string | null } => {
    try {
      const bedingung = bedingungJson !== null ? JSON.parse(bedingungJson) : leaves.length === 0 ? null : leaves.length === 1 ? { feld: leaves[0].feld, op: leaves[0].op, wert: wertVon(leaves[0]) } : { alle: leaves.map((l) => ({ feld: l.feld, op: l.op, wert: wertVon(l) })) }
      return { daten: { name: name.trim(), art, ausloeser, bedingung, aktion: { command: befehl.trim(), payload: JSON.parse(payload || '{}') } } as Daten, fehler: null }
    } catch {
      return { daten: null, fehler: t('regel.json.fehler') }
    }
  })
  const json = $derived(entwurf.daten ? JSON.stringify(entwurf.daten, null, 2) : '')
  const geaendertImEditor = $derived(!regel || JSON.stringify({ name: regel.name, art: regel.art, ausloeser: regel.ausloeser, bedingung: regel.bedingung ?? null, aktion: regel.aktion }) !== JSON.stringify(entwurf.daten))

  // test run: valid for the definition it ran with
  let lauf = $state<{ von: string; r: Schemas['Testlauf'] } | null>(null)
  const probe = $derived(lauf && lauf.von === json ? lauf.r : null)
  async function testen() {
    if (!entwurf.daten) return
    error = null
    try {
      lauf = { von: json, r: await query('regel.testen', { regel: entwurf.daten }) }
    } catch (e) {
      error = e
    }
  }

  async function tun(fn: () => Promise<unknown>) {
    busy = true
    error = null
    warnungen = []
    try {
      await fn()
    } catch (e) {
      error = e
    } finally {
      busy = false
    }
  }
  const speichern = (e: SubmitEvent) => {
    e.preventDefault()
    if (!entwurf.daten) return
    const daten = entwurf.daten
    return tun(async () => {
      if (regel) {
        regel = await command('regel.aendern', { regel_id: regel.regel_id, regel: daten })
        fuellen(regel)
        toast(t('toast.gespeichert'))
      } else {
        const r = await command('regel.anlegen', { regel: daten })
        toast(t('regel.angelegt'))
        go(`/konto/automatisierung/regeln/${r.regel_id}`)
      }
      geaendert()
    })
  }
  const schalten = (an: boolean) =>
    tun(async () => {
      if (!regel) return
      const pruefsumme = probe && probe.pruefsumme === regel.pruefsumme ? probe.pruefsumme : undefined
      const r = an ? await command('regel.aktivieren', { regel_id: regel.regel_id, pruefsumme }) : await command('regel.pausieren', { regel_id: regel.regel_id })
      warnungen = r.warnungen ?? []
      regel = r
      geaendert()
    }).finally(() => regel && laden())

  let taten = $state<Schemas['Tat'][] | null>(null)
  $effect(() => {
    if (regel) query('regel.verlauf', { regel_id: regel.regel_id }).then((x) => (taten = x), () => {})
  })
  const titel = $derived(regel ? regel.name : t('regel.neu'))

  // Work 1b (processes 6a): what a paused Regel booked can be taken back after its preview; the
  // Vorgänge returned by the last Rücknahme can be booked again once the Regel is on.
  const s = $derived(seg())
  let vorschau = $state<QueryResult<'regel.ruecknahme_vorschau'> | null>(null)
  let rn = $state<QueryResult<'regel.ruecknahmen'>>([])
  let rnNeu = $state(0)
  $effect(() => {
    void rnNeu
    if (!regel) return
    const rid = regel.regel_id
    void regel.aktiv
    query('regel.ruecknahme_vorschau', { regel_id: rid }).then((x) => (vorschau = x), () => {})
    query('regel.ruecknahmen', { regel_id: rid }).then((x) => (rn = x), () => {})
  })
  const letzte = $derived(rn[0])
  const zurueck = $derived(letzte ? letzte.vorgaenge.filter((v) => v.offen).length : 0)
  const erneut = () =>
    tun(async () => {
      if (!regel || !letzte) return
      const r = await command('regel.erneut_anwenden', { regel_id: regel.regel_id, ruecknahme_id: letzte.ruecknahme_id })
      toast(t('rn.erneut.done', { n: r.gebucht.length }))
      rnNeu++
    })
</script>

{#if regel && vorschau && s[4] === 'ruecknahme'}
  <Ruecknahme {regel} {vorschau} close={`${basis}/regeln/${regel.regel_id}`} fertig={() => (rnNeu++, laden(), geaendert())} />
{:else}
<Sheet title={titel} sub={regel ? t(`regel.art.${regel.art}` as Key) : undefined} close={basis} {trail} wide>
  {#if regel}
    <p class="satzzeile" data-testid="satz">{regel.satz}</p>
    <div class="actions left">
      <label class="switch"><input type="checkbox" role="switch" checked={regel.aktiv} disabled={busy} onchange={(e) => schalten(e.currentTarget.checked)} /><span>{t(regel.aktiv ? 'regel.an' : 'regel.pausiert')}</span></label>
      <span class="quiet">{regel.aktiv ? t('regel.an.zeile') : regel.pausiert_grund === 'schleife' ? t('regel.schleife.zeile') : regel.pausiert_durch === 'downgrade' ? t('regel.downgrade.zeile') : t('regel.pausiert.zeile')}</span>
    </div>
    {#if letzte}
      <p class="note">{t('rn.stand', { datum: datum(letzte.am), n: letzte.anzahl, betrag: geld(letzte.brutto) })} {#if letzte.uebersprungen.length}{t('rn.offen', { n: letzte.uebersprungen.length })}{/if}</p>
      {#if zurueck}
        <p class="actions left">
          <button type="button" class="btn" disabled={!regel.aktiv || busy} onclick={erneut}>{t('rn.erneut')}</button>
          <span class="quiet">{t(regel.aktiv ? 'rn.erneut.l' : 'rn.erneut.pause', { n: zurueck })}</span>
        </p>
      {/if}
    {/if}
    {#if regel.aktiv}
      <p class="quiet">{t('rn.pausieren.l')}</p>
    {:else if vorschau?.anzahl || vorschau?.zeitraeume.some((z) => z.zustand === 'uebermittelt')}
      <p class="actions left"><a class="btn" href={`${basis}/regeln/${regel.regel_id}/ruecknahme`}>{t('rn.do')}</a><span class="quiet">{t('rn.do.l')}</span></p>
    {:else if vorschau}
      <p class="quiet">{t('rn.nichts')}</p>
    {/if}
  {/if}
  <Refusal {error} />
  <Warnungen {warnungen} />

  <form id="regel-form" onsubmit={speichern}>
    <h3>{t('regel.bausteine')}</h3>
    <div class="bausteine">
      <div class="field"><label for="r-name">{t('regel.name')}</label><input id="r-name" bind:value={name} required autocomplete="off" /></div>
      <div class="field">
        <label for="r-art" use:tip={t('regel.art.tip')}>{t('regel.art')}</label>
        <select id="r-art" bind:value={art} onchange={() => !regel && (befehl = VORSCHLAEGE[art])}>{#each ['kontierungsregel', 'automatisierung', 'webhook_aktion'] as a (a)}<option value={a}>{t(`regel.art.${a}` as Key)}</option>{/each}</select>
      </div>
    </div>
    <fieldset>
      <legend>{t('regel.wenn')}</legend>
      <div class="field">
        <label for="r-ausloeser">{t('regel.ereignis')}</label>
        <select id="r-ausloeser" bind:value={ausloeser}>{#each typen as x (x.typ)}<option value={x.typ}>{x.beschreibung}</option>{/each}</select>
      </div>
      {#if bedingungJson !== null}
        <div class="field"><label for="r-bed">{t('regel.bedingung.json')}</label><textarea id="r-bed" class="mono" rows="6" bind:value={bedingungJson}></textarea></div>
      {:else}
        {#each leaves as l, i (i)}
          <div class="bausteine">
            <div class="field"><label for={`r-f-${i}`}>{t('regel.feld')}</label><select id={`r-f-${i}`} bind:value={l.feld}>{#each typ?.felder ?? [] as f (f.name)}<option value={f.name}>{f.label}</option>{/each}</select></div>
            <div class="field"><label for={`r-o-${i}`}>{t('regel.op')}</label><select id={`r-o-${i}`} bind:value={l.op}>{#each OPS[feldTyp(l.feld)] as o (o)}<option value={o}>{t(`regel.op.${o}` as Key)}</option>{/each}</select></div>
            <div class="field"><label for={`r-w-${i}`}>{t('regel.wert')}</label><input id={`r-w-${i}`} bind:value={l.wert} required autocomplete="off" /></div>
            <button type="button" class="link-btn" onclick={() => leaves.splice(i, 1)}>{t('regel.bedingung.weg')}<span class="sr"> {i + 1}</span></button>
          </div>
        {/each}
        <p><button type="button" class="link-btn" onclick={() => leaves.push({ feld: typ?.felder[0]?.name ?? '', op: OPS[typ?.felder[0]?.typ ?? 'text'][0], wert: '' })}>{t(leaves.length ? 'regel.bedingung.und' : 'regel.bedingung.neu')}</button></p>
      {/if}
    </fieldset>
    <fieldset>
      <legend>{t('regel.dann')}</legend>
      <!-- The action in words; its Command and payload only behind "Experte" (D-262). -->
      {#if regel}<p data-testid="dann">{regel.dann}</p>{/if}
      <details class="experte" open={!regel}>
        <summary>{t('regel.experte')}</summary>
        <div class="field"><label for="r-cmd" use:tip={t('regel.befehl.tip')}>{t('regel.befehl')}</label><input id="r-cmd" class="mono" bind:value={befehl} required autocomplete="off" /></div>
        <div class="field"><label for="r-payload" use:tip={t('regel.payload.tip')}>{t('regel.payload')}</label><textarea id="r-payload" class="mono" rows="5" bind:value={payload}></textarea></div>
        <p class="quiet small">{t('regel.als_json')}</p>
        <textarea class="json mono" data-testid="regel-json" readonly rows="10" aria-label={t('regel.als_json')} value={json}></textarea>
      </details>
    </fieldset>
    {#if entwurf.fehler}<p class="refusal" role="alert">{entwurf.fehler}</p>{/if}
  </form>

  <section aria-labelledby="r-probe">
    <h3 id="r-probe" use:tip={t('regel.probe.tip')}>{t('regel.probe')}</h3>
    {#if probe}
      <p role="status" data-testid="treffer">{t(probe.treffer ? 'regel.probe.n' : 'regel.probe.0', { n: probe.treffer, e: probe.ereignisse })}</p>
      <Warnungen warnungen={probe.warnungen} />
      {#if probe.faelle.length}
        <ul class="rows">
          {#each probe.faelle as f (f.event_id)}
            <li class="row static"><span class="row-label">{datum(f.at, true)}</span><span class="row-value">{t('regel.probe.fall')}</span></li>
          {/each}
        </ul>
      {/if}
      <p class="quiet">{t('regel.probe.nichts')}</p>
    {:else}
      <p class="actions left"><button type="button" class="btn" disabled={!entwurf.daten || !ausloeser} onclick={testen}>{t('regel.probe.aktion')}</button><span class="quiet">{t('regel.probe.nichts')}</span></p>
    {/if}
  </section>

  {#if regel}
    <section aria-labelledby="r-taten">
      <h3 id="r-taten">{t('regel.taten')}</h3>
      {#if taten?.length}
        <ul class="rows">
          {#each taten as x, i (i)}
            <li class="row static">
              <span class="row-label">{datum(x.at, true)}</span>
              <span class="row-value">{x.aktion} · {x.ergebnis === 'ok' ? t('regel.tat.ok') : t('regel.tat.abgelehnt')}{#if x.detail}{' · '}{x.detail}{/if}</span>
              {#if x.objekt.buchung_id}<a class="btn" href={dorthin(`/auswertungen/journal/${x.objekt.buchung_id}`)}>{t('regel.tat.korrigieren')}</a>
              {:else if x.objekt.vorgang_id}<a class="btn" href={`#/eingang/${x.objekt.vorgang_id}`}>{t('regel.tat.vorgang')}</a>{:else}<span></span>{/if}
            </li>
          {/each}
        </ul>
        <p class="quiet">{t('regel.taten.einzeln')}</p>
      {:else if taten}
        <p class="quiet">{t('regel.taten.leer')}</p>
      {/if}
    </section>
  {/if}

  {#snippet foot()}
    <a class="btn" href={basis}>{t('aktion.abbrechen')}</a>
    <button class="btn primary" form="regel-form" disabled={busy || !entwurf.daten || (!!regel && !geaendertImEditor)}>{regel ? t('aktion.speichern') : t('regel.anlegen')}</button>
  {/snippet}
</Sheet>
{/if}
