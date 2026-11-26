<script lang="ts">
  // The entry behind Anlage V, R, S and G (issue #130): a Mietobjekt with its year, a Rente with
  // its year, the profit and Hebesatz of a Betrieb without books. One form open at a time; saving
  // writes the master record (private.set_master_record), then the Angabe of the year (input.set),
  // and keeps every field of the records the form does not show. A refusal names its field
  // ("hebesatz: ..."): that input is marked and the sentence shows below the form. A Betrieb that
  // keeps its books here (has_bookings) gets no profit form, only the way to its Gewinnermittlung.
  import { command, Problem, type Warnung } from '../lib/api'
  import { app } from '../lib/app.svelte'
  import { t } from '../lib/i18n.svelte'
  import { tip } from '../lib/tip'
  import { cent, dezimal } from '../lib/buch'
  import { est, laden, feld, eur, vorname, zwei, JAHR, type Angabe } from '../lib/est.svelte'
  import Refusal from '../lib/Refusal.svelte'
  import Warnungen from '../lib/Warnungen.svelte'

  let { anlage }: { anlage: 'v' | 'r' | 's' | 'g' } = $props()
  type W = Record<string, unknown>
  type Erh = { leistung: string; netto: string; bezahlt: string; verteilung: string; rest: W }
  const e = $derived(est.e)
  const ART = $derived(anlage === 'v' ? 'mietobjekt' : 'rente')
  /** The Angabe of the year of a master record or Betrieb. */
  const jahrVon = (art: string, bezug: string) => e?.angaben.find((a) => a.art === art && a.bezug === bezug)
  const saetze = $derived(e?.stamm.filter((s) => s.art === ART) ?? [])
  /** The Einkunftsart of a Betrieb as recorded, else as its Tätigkeitsart says; never decided here
   * (kb anlage-s-g-aus-euer.md: asked once per Betrieb). Unknown: the Betrieb shows under S and G. */
  const art35 = (id: string, taetigkeit?: string | null) =>
    ((e?.stamm.find((s) => s.art === 'betrieb' && s.bezug === id)?.werte as W | undefined)?.einkunftsart as string | undefined) ??
    (taetigkeit === 'freiberuflich' ? 'selbstaendige_arbeit' : taetigkeit === 'gewerbebetrieb' ? 'gewerbebetrieb' : '')
  const betriebe = $derived((app.info?.betriebe ?? []).filter((b) => b.id === offen || ['', anlage === 's' ? 'selbstaendige_arbeit' : 'gewerbebetrieb'].includes(art35(b.id, b.taetigkeitsart))))
  const name = (i: number) => vorname(e?.personen[i]?.name ?? '')

  let offen = $state<string | null>(null)
  let f = $state<Record<string, string>>({})
  let erh = $state<Erh[]>([])
  let fehler = $state<unknown>(null)
  let warn = $state<Warnung[]>([])
  let laeuft = $state(false)
  const bad = $derived(fehler instanceof Problem ? (/^([a-z_]+):/.exec(fehler.detail)?.[1] ?? null) : null)
  /** The refusal as a sentence for a person: the field it names is marked, so its name goes. */
  const anzeige = $derived(
    fehler instanceof Problem && bad
      ? new Problem({ code: fehler.code, status: fehler.status, next_step: fehler.next_step, detail: fehler.detail.replace(/^[a-z_]+:\s*/, '').replace(/^./, (c) => c.toUpperCase()) })
      : fehler,
  )

  /** An amount of a record as typed text; `roh` for text, dates and whole numbers. */
  const txt = (w: unknown, k: string) => feld({ werte: w } as Angabe, k)
  const roh = (w: unknown, k: string) => String((w as W | undefined)?.[k] ?? '')
  /** Typed amount to the API decimal; '' is absent. Negative only where the field allows it (pattern). */
  const opt = (s: string | undefined) => (s?.trim() ? dezimal(cent(s) ?? 0) : null)
  const amt = (s: string | undefined) => opt(s) ?? '0'

  function oeffnen(id: string) {
    fehler = null
    warn = []
    erh = []
    offen = id
    if (anlage === 'v') {
      const s = saetze.find((x) => x.id === id)?.werte as W | undefined
      const j = jahrVon('mietobjekt_jahr', id)?.werte as W | undefined
      const fa = (j?.fahrten ?? {}) as W
      f = Object.fromEntries([
        ...['bezeichnung', 'lage', 'fertigstellung', 'uebergang', 'kaufvertrag_am', 'vermietung_ende'].map((k) => [k, roh(s, k)]),
        ...['anschaffungskosten', 'gebaeudeanteil', 'anteil_a_prozent'].map((k) => [k, txt(s, k)]),
        ...['miete', 'umlagen', 'nachzahlung', 'zinsen', 'umgelegte_kosten', 'nicht_umgelegte_kosten', 'sonstige_kosten'].map((k) => [k, txt(j, k)]),
        ['anzahl', roh(fa, 'anzahl')],
        ['einfache_km', roh(fa, 'einfache_km')],
      ])
      if (!zwei(e)) f.anteil_a_prozent = '100'
      erh = ((j?.erhaltung ?? []) as W[]).map((x) => ({ leistung: String(x.leistung ?? ''), netto: txt(x, 'netto'), bezahlt: String(x.bezahlt ?? ''), verteilung: String(x.verteilung_jahre ?? ''), rest: x }))
    } else if (anlage === 'r') {
      const s = saetze.find((x) => x.id === id)
      const w = s?.werte as W | undefined
      const j = jahrVon('rente_jahr', id)?.werte
      f = {
        person: s?.bezug ?? e?.personen[0]?.id ?? '',
        art: String(w?.art ?? 'basis'),
        traeger: roh(w, 'traeger'),
        beginn: roh(w, 'beginn'),
        steuerfreier_teil: txt(w, 'steuerfreier_teil'),
        jahresbetrag_folgejahr: txt(w, 'jahresbetrag_folgejahr'),
        jahresbetrag: txt(j, 'jahresbetrag'),
        anpassungsbetrag: txt(j, 'anpassungsbetrag'),
      }
    } else {
      const b = betriebe.find((x) => x.id === id)
      const j = jahrVon('gewinn', id)?.werte
      f = { einkunftsart: art35(id, b?.taetigkeitsart), ...Object.fromEntries(['gewinn', 'hebesatz', 'messbetrag_bescheid', 'gewerbesteuer_bescheid'].map((k) => [k, txt(j, k)])) }
    }
  }

  async function speichern(ev: SubmitEvent) {
    ev.preventDefault()
    if (!e || !offen) return
    laeuft = true
    fehler = null
    warn = []
    const neu = offen === 'neu'
    try {
      if (anlage === 'v') {
        const alt = (saetze.find((x) => x.id === offen)?.werte ?? {}) as W
        const s = await command('private.set_master_record', {
          ...(neu ? {} : { id: offen }),
          art: 'mietobjekt',
          werte: {
            ...alt,
            bezeichnung: f.bezeichnung,
            lage: f.lage || null,
            fertigstellung: Number(f.fertigstellung),
            uebergang: f.uebergang,
            kaufvertrag_am: f.kaufvertrag_am || null,
            vermietung_ende: f.vermietung_ende || null,
            anschaffungskosten: opt(f.anschaffungskosten),
            gebaeudeanteil: amt(f.gebaeudeanteil),
            anteil_a_prozent: amt(f.anteil_a_prozent),
          },
        })
        offen = s.id // a retry after a refused year updates this record
        const a = jahrVon('mietobjekt_jahr', s.id)
        const fahrten = f.anzahl || f.einfache_km ? { ...((a?.werte as W | undefined)?.fahrten as W), anzahl: Number(f.anzahl || 0), einfache_km: Number(f.einfache_km || 0) } : null
        const erhaltung = erh.map((x) => ({ ...x.rest, leistung: x.leistung, netto: amt(x.netto), bezahlt: Number(x.bezahlt), verteilung_jahre: x.verteilung ? Number(x.verteilung) : null }))
        const werte = { ...(a?.werte as W), ...Object.fromEntries(['miete', 'umlagen', 'nachzahlung', 'zinsen', 'umgelegte_kosten', 'nicht_umgelegte_kosten', 'sonstige_kosten'].map((k) => [k, amt(f[k])])), fahrten, erhaltung }
        const r = await command('input.set', { jahr: JAHR, ...(a ? { id: a.id } : {}), art: 'mietobjekt_jahr', bezug: s.id, werte })
        warn = [...(s.warnungen ?? []), ...(r.warnungen ?? [])]
      } else if (anlage === 'r') {
        const alt = (saetze.find((x) => x.id === offen)?.werte ?? {}) as W
        const basis = f.art === 'basis'
        const s = await command('private.set_master_record', {
          ...(neu ? {} : { id: offen }),
          art: 'rente',
          bezug: f.person,
          werte: { ...alt, art: f.art, traeger: f.traeger || null, beginn: f.beginn, steuerfreier_teil: basis ? opt(f.steuerfreier_teil) : null, jahresbetrag_folgejahr: basis ? opt(f.jahresbetrag_folgejahr) : null },
        })
        offen = s.id
        const a = jahrVon('rente_jahr', s.id)
        const r = await command('input.set', { jahr: JAHR, ...(a ? { id: a.id } : {}), art: 'rente_jahr', bezug: s.id, werte: { ...(a?.werte as W), jahresbetrag: amt(f.jahresbetrag), anpassungsbetrag: basis ? opt(f.anpassungsbetrag) : null } })
        warn = [...(s.warnungen ?? []), ...(r.warnungen ?? [])]
      } else {
        // the profit first: a refused figure leaves the Einkunftsart (and so the Anlage) as it was
        const g = f.einkunftsart === 'gewerbebetrieb'
        const a = jahrVon('gewinn', offen)
        const werte = { ...(a?.werte as W), gewinn: amt(f.gewinn), hebesatz: g ? opt(f.hebesatz) : null, messbetrag_bescheid: g ? opt(f.messbetrag_bescheid) : null, gewerbesteuer_bescheid: g ? opt(f.gewerbesteuer_bescheid) : null }
        const r = await command('input.set', { jahr: JAHR, ...(a ? { id: a.id } : {}), art: 'gewinn', bezug: offen, werte })
        const s = await command('private.set_master_record', { art: 'betrieb', bezug: offen, werte: { einkunftsart: f.einkunftsart } })
        warn = [...(r.warnungen ?? []), ...(s.warnungen ?? [])]
        // the Betrieb now stands in the other Anlage: go there
        if (g !== (anlage === 'g')) location.hash = '#/privat/est/anlagen/' + (g ? 'g' : 's')
      }
      offen = null
    } catch (x) {
      fehler = x
    } finally {
      laeuft = false
      await laden()
    }
  }

  async function entfernen(id: string) {
    fehler = null
    try {
      await command('private.remove_master_record', { id })
      offen = null
    } catch (x) {
      fehler = x
    }
    await laden()
  }

  /** "Miete 9.000,00 €" or "2025 fehlt" for a row of the list. */
  const zeile = (id: string) => {
    const j = jahrVon(anlage === 'v' ? 'mietobjekt_jahr' : anlage === 'r' ? 'rente_jahr' : 'gewinn', id)?.werte as W | undefined
    if (!j) return t('anl.e.jahr.fehlt', { jahr: JAHR })
    return anlage === 'v' ? t('anl.e.miete.kurz', { betrag: eur(j.miete as string) }) : anlage === 'r' ? eur(j.jahresbetrag as string) : eur(j.gewinn as string)
  }
  const PLUS = '^-?[0-9.]*(,[0-9]{1,2})?$|^-?[0-9]*(\\.[0-9]{1,2})?$'
  const BETRAG = '^[0-9.]*(,[0-9]{1,2})?$|^[0-9]*(\\.[0-9]{1,2})?$'
</script>

{#snippet eingabe(k: string, label: string, art: 'betrag' | 'plus' | 'text' | 'date' | 'jahr' | 'zahl' = 'betrag', pflicht = false, hilfe = '')}
  <label class="field" for={'ae-' + k}>
    <span>{#if hilfe}<span class="term" use:tip={hilfe}>{label}</span>{:else}{label}{/if}</span>
    {#if art === 'betrag' || art === 'plus'}
      <input id={'ae-' + k} inputmode="decimal" pattern={art === 'plus' ? PLUS : BETRAG} bind:value={f[k]} required={pflicht} aria-invalid={bad === k || undefined} />
    {:else if art === 'date'}
      <input id={'ae-' + k} type="date" bind:value={f[k]} required={pflicht} aria-invalid={bad === k || undefined} />
    {:else if art === 'text'}
      <input id={'ae-' + k} bind:value={f[k]} required={pflicht} aria-invalid={bad === k || undefined} />
    {:else}
      <input id={'ae-' + k} type="number" min={art === 'jahr' ? 1000 : 0} max={art === 'jahr' ? 9999 : undefined} bind:value={f[k]} required={pflicht} aria-invalid={bad === k || undefined} />
    {/if}
  </label>
{/snippet}

{#snippet formular()}
  <form class="formular" onsubmit={speichern} data-testid="anlage-formular">
    {#if anlage === 'v'}
      <fieldset>
        <legend>{t('anl.e.objekt')}</legend>
        <div class="grid">
          {@render eingabe('bezeichnung', t('anl.e.bezeichnung'), 'text', true)}
          {@render eingabe('lage', t('anl.e.lage'), 'text')}
          {@render eingabe('fertigstellung', t('anl.e.fertigstellung'), 'jahr', true, t('anl.e.fertigstellung.tip'))}
          {@render eingabe('uebergang', t('anl.e.uebergang'), 'date', true, t('anl.e.uebergang.tip'))}
          {@render eingabe('kaufvertrag_am', t('anl.e.kaufvertrag'), 'date')}
          {@render eingabe('vermietung_ende', t('anl.e.ende'), 'date')}
          {@render eingabe('anschaffungskosten', t('anl.e.ak'))}
          {@render eingabe('gebaeudeanteil', t('anl.e.gebaeude'), 'betrag', true, t('anl.e.gebaeude.tip'))}
          {#if zwei(e)}{@render eingabe('anteil_a_prozent', t('anl.e.anteil', { name: name(0) }), 'betrag', true, t('anl.e.anteil.tip', { name: name(0), andere: name(1) }))}{/if}
        </div>
      </fieldset>
      <fieldset>
        <legend>{t('anl.e.jahr', { jahr: JAHR })}</legend>
        <div class="grid">
          {@render eingabe('miete', t('anl.e.miete'))}
          {@render eingabe('umlagen', t('anl.e.umlagen'))}
          {@render eingabe('nachzahlung', t('anl.e.nachzahlung'), 'plus', false, t('anl.e.nachzahlung.tip'))}
          {@render eingabe('zinsen', t('anl.e.zinsen'))}
          {@render eingabe('umgelegte_kosten', t('anl.e.umgelegt'), 'betrag', false, t('anl.e.umgelegt.tip'))}
          {@render eingabe('nicht_umgelegte_kosten', t('anl.e.nicht_umgelegt'), 'betrag', false, t('anl.e.nicht_umgelegt.tip'))}
          {@render eingabe('sonstige_kosten', t('anl.e.sonstige'))}
          {@render eingabe('anzahl', t('anl.e.fahrten'), 'zahl')}
          {@render eingabe('einfache_km', t('anl.e.km'), 'zahl')}
        </div>
      </fieldset>
      <fieldset class:bad={bad === 'erhaltung'}>
        <legend>{t('anl.e.erhaltung')}</legend>
        {#each erh as x, i (i)}
          <div class="grid erh">
            <label class="field" for={'ae-l' + i}><span>{t('anl.e.leistung')}</span><input id={'ae-l' + i} type="date" bind:value={x.leistung} required /></label>
            <label class="field" for={'ae-n' + i}><span>{t('anl.e.netto')}</span><input id={'ae-n' + i} inputmode="decimal" pattern={BETRAG} bind:value={x.netto} required /></label>
            <label class="field" for={'ae-b' + i}><span>{t('anl.e.bezahlt')}</span><input id={'ae-b' + i} type="number" min="1000" max="9999" bind:value={x.bezahlt} required /></label>
            <label class="field" for={'ae-v' + i}><span><span class="term" use:tip={t('anl.e.verteilung.tip')}>{t('anl.e.verteilung')}</span></span>
              <select id={'ae-v' + i} bind:value={x.verteilung}><option value="">{t('anl.e.verteilung.sofort')}</option>{#each [2, 3, 4, 5] as n (n)}<option value={String(n)}>{t('anl.e.verteilung.n', { n })}</option>{/each}</select>
            </label>
            <button type="button" class="link-btn" onclick={() => erh.splice(i, 1)}>{t('anl.e.erhaltung.weg')}</button>
          </div>
        {/each}
        <button type="button" class="btn" onclick={() => erh.push({ leistung: '', netto: '', bezahlt: String(JAHR), verteilung: '', rest: {} })}>{t('anl.e.erhaltung.neu')}</button>
      </fieldset>
    {:else if anlage === 'r'}
      <div class="grid">
        {#if zwei(e)}
          <label class="field" for="ae-person"><span>{t('anl.e.person')}</span>
            <select id="ae-person" bind:value={f.person}>{#each e?.personen ?? [] as p (p.id)}<option value={p.id}>{p.name}</option>{/each}</select>
          </label>
        {/if}
        <fieldset class="wahl"><legend>{t('anl.e.art')}</legend>
          <label class="check"><input type="radio" name="ae-art" value="basis" bind:group={f.art} /> <span class="term" use:tip={t('anl.e.art.basis.tip')}>{t('anl.e.art.basis')}</span></label>
          <label class="check"><input type="radio" name="ae-art" value="privat" bind:group={f.art} /> {t('anl.e.art.privat')}</label>
        </fieldset>
        {@render eingabe('traeger', t('anl.e.traeger'), 'text')}
        {@render eingabe('beginn', t('anl.e.beginn'), 'date', true)}
        {@render eingabe('jahresbetrag', t('anl.e.jahresbetrag', { jahr: JAHR }), 'betrag', true)}
        {#if f.art === 'basis'}
          {@render eingabe('anpassungsbetrag', t('anl.e.anpassung'), 'betrag', false, t('anl.e.anpassung.tip'))}
          {@render eingabe('steuerfreier_teil', t('anl.e.steuerfrei'), 'betrag', false, t('anl.e.steuerfrei.tip'))}
          {@render eingabe('jahresbetrag_folgejahr', t('anl.e.folgejahr'))}
        {/if}
      </div>
    {:else}
      <div class="grid">
        <fieldset class="wahl"><legend><span class="term" use:tip={t('anl.e.einkunftsart.tip')}>{t('anl.e.einkunftsart')}</span></legend>
          <label class="check"><input type="radio" name="ae-ea" value="selbstaendige_arbeit" bind:group={f.einkunftsart} required /> {t('anl.s')}</label>
          <label class="check"><input type="radio" name="ae-ea" value="gewerbebetrieb" bind:group={f.einkunftsart} /> {t('anl.g')}</label>
        </fieldset>
        {@render eingabe('gewinn', t('anl.e.gewinn', { jahr: JAHR }), 'plus', true, t('anl.e.gewinn.tip'))}
        {#if f.einkunftsart === 'gewerbebetrieb'}
          {@render eingabe('hebesatz', t('anl.e.hebesatz'), 'betrag', true)}
          {@render eingabe('messbetrag_bescheid', t('anl.e.messbetrag'))}
          {@render eingabe('gewerbesteuer_bescheid', t('anl.e.gewst'))}
        {/if}
      </div>
    {/if}
    <Refusal error={anzeige} />
    <div class="actions left">
      <button class="btn primary" type="submit" disabled={laeuft}>{t('anl.e.speichern')}</button>
      <button class="btn" type="button" onclick={() => ((offen = null), (fehler = null))}>{t('anl.e.abbrechen')}</button>
      {#if offen !== 'neu' && anlage !== 's' && anlage !== 'g'}<button class="link-btn" type="button" onclick={() => entfernen(offen!)}>{t('anl.e.entfernen')}</button>{/if}
    </div>
  </form>
{/snippet}

<section class="eingabe" data-testid="anlage-eingabe">
  <h2 class="label">{t(anlage === 'v' ? 'anl.e.v.titel' : anlage === 'r' ? 'anl.e.r.titel' : 'hh.betriebe')}</h2>
  <Warnungen warnungen={warn} />
  {#if anlage === 's' || anlage === 'g'}
    {#if !betriebe.length}<p class="small">{t('anl.e.b.keine')} <a href="#/konto/unternehmen/betriebe">{t('anl.e.b.anlegen')}</a></p>{/if}
    <ul class="plain liste">
      {#each betriebe as b (b.id)}
        {#if b.has_bookings}
          <li><span>{b.bezeichnung}<br /><span class="small quiet">{t('anl.e.gebucht')}</span></span><span></span><a class="btn" href={app.info?.bilanz ? `#/steuern/jahresabschluss/${JAHR}` : `#/steuern/euer-${JAHR}`}>{t('anl.e.gewinnermittlung')}<span class="sr"> {b.bezeichnung}</span></a></li>
        {:else}
        <li><span>{b.bezeichnung}</span><span class="num">{zeile(b.id)}</span>{#if offen !== b.id}<button type="button" class="btn" onclick={() => oeffnen(b.id)}>{t(jahrVon('gewinn', b.id) ? 'anl.e.aendern' : 'anl.e.gewinn.erfassen')}<span class="sr"> {b.bezeichnung}</span></button>{:else}<span></span>{/if}</li>
        {#if offen === b.id}<li class="offen">{@render formular()}</li>{/if}
        {/if}
      {/each}
    </ul>
  {:else}
    <ul class="plain liste">
      {#each saetze as s (s.id)}
        {@const w = s.werte as W}
        <li><span>{anlage === 'v' ? w.bezeichnung : `${w.traeger ?? t(w.art === 'basis' ? 'anl.e.art.basis' : 'anl.e.art.privat')}, ${vorname(e?.personen.find((p) => p.id === s.bezug)?.name ?? '')}`}</span><span class="num">{zeile(s.id)}</span>{#if offen !== s.id}<button type="button" class="btn" onclick={() => oeffnen(s.id)}>{t('anl.e.aendern')}<span class="sr"> {String(w.bezeichnung ?? w.traeger ?? '')}</span></button>{:else}<span></span>{/if}</li>
        {#if offen === s.id}<li class="offen">{@render formular()}</li>{/if}
      {/each}
    </ul>
    {#if offen === 'neu'}{@render formular()}{:else if !offen}<p><button type="button" class="btn primary" onclick={() => oeffnen('neu')}>{t(anlage === 'v' ? 'anl.e.v.neu' : 'anl.e.r.neu')}</button></p>{/if}
  {/if}
  {#if !offen}<Refusal error={fehler} />{/if}
</section>

<style>
  .eingabe {
    margin-top: var(--s5);
  }
  .label {
    font-size: var(--fs-md);
    margin: var(--s5) 0 var(--s2);
  }
  .plain {
    list-style: none;
    margin: 0 0 var(--s3);
    padding: 0;
  }
  .liste li {
    display: grid;
    grid-template-columns: minmax(0, 1fr) auto auto;
    gap: var(--s2) var(--s4);
    align-items: center;
    padding: var(--s2) 0;
    border-bottom: var(--hairline);
  }
  .liste li.offen {
    display: block;
  }
  .formular {
    display: grid;
    gap: var(--s3);
    padding: var(--s3) 0;
  }
  fieldset {
    border: 0;
    padding: 0;
    margin: 0;
  }
  legend {
    font-weight: var(--fw-semibold);
    margin-bottom: var(--s2);
  }
  .grid {
    display: grid;
    grid-template-columns: repeat(auto-fill, minmax(min(100%, 15rem), 1fr));
    gap: 0 var(--s4);
    align-items: end;
  }
  .erh {
    border-bottom: var(--hairline);
    margin-bottom: var(--s3);
  }
  .erh .link-btn {
    justify-self: start;
    margin-bottom: var(--s3);
  }
  .wahl {
    display: flex;
    flex-wrap: wrap;
    gap: var(--s2) var(--s4);
    align-content: flex-start;
    margin-bottom: var(--s4);
    grid-column: 1 / -1;
  }
  .wahl .check {
    margin: 0;
  }
  input[aria-invalid='true'],
  .bad input {
    border-color: var(--attn);
  }
</style>
