<script lang="ts">
  // Interview of the Einkommensteuererklärung (Privat 1), full screen: one topic per step, each a
  // route (#/privat/est/<schritt>), a column per Person, the estimate and "Dieser Abschnitt" beside
  // the fields moving with every entry, the sources as links below the fields, "Später
  // weitermachen" in the top line. Every write is a Command; every figure comes from the instance.
  import { command, query, hochladen } from '../lib/api'
  import { t, lang } from '../lib/i18n.svelte'
  import { go, seg } from '../lib/router.svelte'
  import { tip } from '../lib/tip'
  import type { Key } from '../lib/strings'
  import { est, laden, tun, setze, stamm, stammSetze, angaben, feld, betrag, eur, zwei, vorname, offen, punkt, SCHRITTE, QUELLEN, KB, ERGEBNIS, JAHR, pfad, gewaehlt, schritteVon, erledigt as tick, type Schritt, type Angabe } from '../lib/est.svelte'
  import { cent, dezimal } from '../lib/buch'
  import Icon from '../lib/Icon.svelte'
  import Quelle from '../lib/Quelle.svelte'
  import Refusal from '../lib/Refusal.svelte'
  import Warnungen from '../lib/Warnungen.svelte'
  import EstZurueck from '../lib/EstZurueck.svelte'
  import HomeOfficeDays from '../lib/HomeOfficeDays.svelte'
  import EstLage from '../lib/EstLage.svelte'
  import EstAbruf from '../lib/EstAbruf.svelte'

  laden()
  const e = $derived(est.e)
  const ersterOffen = $derived(e?.abschnitte.find((a) => !a.done && (SCHRITTE as readonly string[]).includes(a.abschnitt))?.abschnitt as Schritt | undefined)
  const id = $derived<Schritt>((SCHRITTE as readonly string[]).includes(seg()[2] ?? '') ? (seg()[2] as Schritt) : (ersterOffen ?? 'personen'))
  /** The steps the situation leaves (#65); the hidden ones stay reachable below the bar. */
  const versteckt = $derived<readonly string[]>(e?.hidden_sections ?? [])
  const schritte = $derived(schritteVon(e, id))
  const nr = $derived(schritte.indexOf(id))
  const ihr = $derived(zwei(e))
  /** Per Person: the home-office days are stored for both sides (HomeOfficeDays). */
  let hoGesetzt = $state<Record<string, boolean>>({})
  /** "ihr" for two Personen, "du" for one: the `.ihr` variant of a key when there is one. */
  const tz = (k: string, v: Record<string, string | number> = {}) => t((ihr ? k : k + '.du') as Key, v)
  /** the bar of steps scrolls (phone): keep the current one in view */
  let leiste = $state<HTMLElement>()
  $effect(() => {
    id
    leiste?.querySelector('[aria-current]')?.scrollIntoView({ inline: 'center', block: 'nearest' })
  })
  const erledigt = (x: string) => tick(e, x)
  /** The progress bar counts the steps the bar shows, ticked as the bar ticks them. */
  const fertig = $derived(schritte.filter(erledigt).length)

  // "Dieser Abschnitt": the outcome with and without the section's Angaben, after every change.
  let wirkung = $state<string | null>(null)
  $effect(() => {
    const abschnitt = id
    void e
    wirkung = null
    if (!e || abschnitt === 'personen' || abschnitt === 'pruefung') return
    query('tax_return.effect', { year: JAHR, abschnitt }).then(
      (r) => abschnitt === id && (wirkung = String(r.wirkung)),
      () => {},
    )
  })

  let heading = $state<HTMLElement>()
  $effect(() => {
    void id
    heading?.focus()
  })

  async function weiter(ev: SubmitEvent) {
    ev.preventDefault()
    const r = await tun(() => command('tax_return.set_section', { year: JAHR, abschnitt: id, done: true }))
    if (r) go(id === 'pruefung' ? ERGEBNIS : pfad(schritte[nr + 1]))
  }

  /** Files one Beleg and links it to the Angabe it supports. */
  async function belegZu(art: string, bezug: string | null, files: FileList | null, aufwand?: string) {
    if (!files?.length) return
    est.error = null
    try {
      const seiten = []
      for (const f of files) seiten.push((await hochladen(f)).hash)
      const r = await command('beleg.deliver', { pages: seiten, channel: 'app' }, { idempotencyKey: crypto.randomUUID() })
      await setze(art, bezug, {}, aufwand, r.beleg_id)
    } catch (x) {
      est.error = x
    }
  }

  // A topic Decuma does not compute (D-425): its own entries, typed on the lines it names.
  type Offen = NonNullable<typeof e>['result']['not_computed'][number]
  // `line` is text ("26a"); entries stored before it was may hold a number.
  type Eigen = { form: string; line: string | number; amount: string }
  const FORM: Record<string, string> = { kap: 'Anlage KAP', n: 'Anlage N', est1a: 'Hauptvordruck', rav: 'Anlage R-AV/bAV' }
  const eigene = (n: Offen) => (e?.angaben ?? []).filter((a) => a.kind === 'own_entry' && n.entry_lines.some((l) => l.form === (a.werte as Eigen).form && l.line === String((a.werte as Eigen).line)))
  const zeileVon = (n: Offen, w: Eigen) => n.entry_lines.find((l) => l.form === w.form && l.line === String(w.line))
  // Inside the step's own form, so a div with its own button (and Enter) instead of a nested form.
  async function eintragen(box: HTMLElement) {
    const v = (name: string) => (box.querySelector(`[name="${name}"]`) as HTMLInputElement | HTMLSelectElement | null)?.value
    const [form, line] = String((box.querySelector('input[type=radio]:checked') as HTMLInputElement | null)?.value).split(':')
    const c = cent(v('betrag'))
    if (c === null) return
    const r = await tun(() => command('input.set', { year: JAHR, kind: 'own_entry', bezug: v('person') ?? e!.persons[0].id, werte: { form, line, amount: dezimal(c) } }))
    const betrag = box.querySelector('[name="betrag"]') as HTMLInputElement | null
    if (r && betrag) betrag.value = ''
  }

  const lsb = (p: string) => (e ? angaben(e, 'lohnsteuerbescheinigung', p)[0] : undefined)
  const arbeit = (p: string) => (e ? angaben(e, 'arbeit', p)[0] : undefined)
  const vorsorge = (p: string) => (e ? angaben(e, 'vorsorge', p)[0] : undefined)
  const aufwand = (art: string) => (e ? angaben(e, 'aufwand', null, art)[0] : undefined)
  const kinder = $derived(e?.stamm.filter((s) => s.kind === 'kind') ?? [])
  const LSB = [
    ['bruttoarbeitslohn', 'nr3'],
    ['lohnsteuer', 'nr4'],
    ['solidaritaetszuschlag', 'nr5'],
    ['kirchensteuer', 'nr6'],
    ['rv_arbeitgeber', 'nr22a'],
    ['rv_arbeitnehmer', 'nr23a'],
    ['kv', 'nr25'],
    ['pv', 'nr26'],
    ['av', 'nr27'],
  ] as const
  const ganz = (s: string) => Math.max(0, Math.floor(Number(s) || 0))
  /** A field of an Angabe as stored (text, date, choice), '' when absent. */
  const roh = (a: Angabe | undefined, k: string) => String((a?.werte as Record<string, unknown> | undefined)?.[k] ?? '')
  /** An Angabe with an amount: its details are asked. */
  const hat = (a: Angabe | undefined) => Number(roh(a, 'betrag')) > 0
  type PersonWerte = { geburtsdatum?: string | null; identifikationsnummer?: string | null; religion?: string | null; iban?: string | null; bic?: string | null }
  const pw = (pid: string) => (stamm(e, 'person', pid)?.werte ?? {}) as PersonWerte
  const norm = (x: string | null | undefined) => (x ?? '').replace(/\s/g, '').toUpperCase()
  // The refund account: on the record of each holder (the same IBAN on both is their joint account).
  const konto = $derived.by(() => {
    const ps = e?.persons ?? []
    const erster = ps.find((p) => pw(p.id).iban)
    const iban = erster ? norm(pw(erster.id).iban) : ''
    return { iban, bic: erster ? (pw(erster.id).bic ?? '') : '', inhaber: iban ? ps.filter((p) => norm(pw(p.id).iban) === iban).map((p) => p.id) : [] }
  })
  const auslaendisch = $derived(!!konto.iban && !konto.iban.startsWith('DE'))
  async function kontoSetze(iban: string, bic: string, inhaber: string[]) {
    if (!e) return
    const i = norm(iban)
    const b = i && !i.startsWith('DE') && bic.trim() ? bic.trim().toUpperCase() : null
    const wer = inhaber.length ? inhaber : [e.persons[0].id]
    for (const p of e.persons) {
      const an = !!i && wer.includes(p.id)
      const w = pw(p.id)
      if (an ? norm(w.iban) === i && (w.bic ?? null) === b : !w.iban) continue
      await stammSetze('person', an ? { iban: i, bic: b } : { iban: null, bic: null }, p.id)
    }
  }
  const VERSICHERUNG = ['accident_liability_risk', 'unemployment', 'disability'] as const
  const EMPFAENGER = ['germany', 'eu_eea'] as const
  // Religionsschlüssel of ELSTER (Jahresdokumentation E10, E0100402), in its order.
  const RELIGION = ['11', '02', '03', '04', '05', '20', '21', '07', '16', '13', '14', '15', '17', '25', '12', '19', '18', '26', '27', '28', '29', '24', '10'] as const
  const VERHAELTNIS = ['biological', 'foster', 'grand_or_stepchild'] as const
  type KindWerte = { name: string; monate?: number; geburtsdatum?: string | null; family_benefits_office?: string | null; relation?: string | null; other_parent?: string | null; other_parent_died_on?: string | null; other_parent_unknown?: boolean }
  /** How the other parent of a child of one parent is named: by name, by the day of death, or unknown. */
  const anderer = (w: KindWerte) => (w.other_parent_unknown ? 'unbekannt' : w.other_parent_died_on ? 'tod' : 'name')
  // The choice before its detail: "Ist gestorben" shows the day before one is typed.
  let andereWahl = $state<Record<string, string>>({})
  const kid = (x: string) => 'f-' + x.replace(/[^a-z0-9]/gi, '-')

  // Anlage KAP (kb anlage-kap.md): several Steuerbescheinigungen and items abroad per Person, each
  // its own Angabe written by id; the Anträge and carry-forwards in one Angabe `kapitalvermoegen`.
  const BESCHEINIGUNG = ['kapitalertraege', 'aktiengewinne', 'verlust_ohne_aktien', 'verlust_aktien', 'verlust_termingeschaefte', 'verlust_ausfall', 'sparer_pauschbetrag', 'kapitalertragsteuer', 'solidaritaetszuschlag', 'kirchensteuer', 'quellensteuer_angerechnet', 'quellensteuer_nicht_angerechnet'] as const
  const VORTRAG = ['sparer_pauschbetrag_nicht_erklaert', 'verlustvortrag_aktien', 'verlustvortrag_sonstige'] as const
  const AUSLAND = ['interest', 'dividend', 'share_sale', 'other_sale', 'investment_fund'] as const
  const alle = (art: string, p: string) => (e ? angaben(e, art, p) : [])
  const neu = (art: string, p: string, werte: Record<string, unknown>) => tun(() => command('input.set', { year: JAHR, kind: art, bezug: p, werte }))
  const andern = (a: Angabe, patch: Record<string, unknown>) => tun(() => command('input.set', { year: JAHR, id: a.id, kind: a.kind, bezug: a.bezug, werte: { ...(a.werte as object), ...patch }, beleg_ids: a.beleg_ids }))
  const kurs = (s: string) => (s.trim() ? betrag(s) : null)
  /** A rate keeps its decimals (1,0834 or 1.0834); not a number: none. */
  const rate = (s: string) => (/^\d+([.,]\d+)?$/.test(s.trim()) ? s.trim().replace(',', '.') : null)
  const zahlText = (v: string | null | undefined) => (v ? feld({ werte: { v } } as unknown as Angabe, 'v') : '')
  const rateText = (v: string | null | undefined) => (v ? (lang() === 'de' ? String(v).replace('.', ',') : String(v)) : '')
  type Umger = { amount: string; rate?: string | null }
  const z5 = (a: Angabe | undefined) => ({ true: 'ja', false: 'nein' })[roh(a, 'ueberpruefung') as 'true' | 'false'] ?? 'auto'
</script>

{#snippet geldfeld(fid: string, k: string, a: Angabe | undefined, schreibe: (v: string) => void, wer = '')}
  <label class="field" for={kid(fid)}>
    <span><span class="term" use:tip={t(`es.f.${k}.tip` as Key)}>{t(`es.f.${k}` as Key)}</span>{#if wer}<span class="sr"> {wer}</span>{/if}</span>
    <span class="eingabe"><input id={kid(fid)} inputmode="decimal" autocomplete="off" value={a ? feld(a, fid.split(':')[0]) : ''} onchange={(ev) => schreibe(betrag(ev.currentTarget.value))} /><span aria-hidden="true">€</span></span>
  </label>
{/snippet}
{#snippet zahlfeld(fid: string, k: string, wert: string, schreibe: (v: number) => void, einheit: string, wer = '')}
  <label class="field" for={kid(fid)}>
    <span><span class="term" use:tip={t(`es.f.${k}.tip` as Key)}>{t(`es.f.${k}` as Key)}</span>{#if wer}<span class="sr"> {wer}</span>{/if}</span>
    <span class="eingabe"><input id={kid(fid)} type="number" min="0" step="1" value={wert} onchange={(ev) => schreibe(ganz(ev.currentTarget.value))} /><span aria-hidden="true">{einheit}</span></span>
  </label>
{/snippet}
{#snippet janein(name: string, frage: string, wert: string, schreibe: (v: boolean) => void)}
  <fieldset class="frage" data-frage={name}>
    <legend><span class="status attn">{t('es.frage')}</span> {frage}</legend>
    <label class="check"><input type="radio" {name} checked={wert === 'true'} onchange={() => schreibe(true)} /> {t('es.ja')}</label>
    <label class="check"><input type="radio" {name} checked={wert === 'false'} onchange={() => schreibe(false)} /> {t('es.nein')}</label>
  </fieldset>
{/snippet}
{#snippet wahl(name: string, frage: string, optionen: readonly string[], prefix: string, wert: string, schreibe: (v: string) => void)}
  <fieldset class="wahl" data-frage={name}>
    <legend>{frage}</legend>
    {#each optionen as o (o)}<label class="check"><input type="radio" {name} checked={wert === o} onchange={() => schreibe(o)} /> {t(`${prefix}.${o}` as Key)}</label>{/each}
  </fieldset>
{/snippet}
{#snippet merke(text: string, fall = false)}
  <p class="merke small">{#if fall}<span class="status attn">{t('es.fall')}</span>{/if} {text}</p>
{/snippet}

<div class="frame">
  <header class="top">
    <span class="wordmark"><img class="wm" src="/wordmark.svg" alt="Decuma" width="134" height="26" /></span>
    <span class="small was">{t('pv.title')} · {t('es.step', { n: nr + 1, of: schritte.length })}</span>
    <a class="quiet" href="#/startseite">{t('es.later')}</a>
  </header>
  <div class="fortschritt" role="progressbar" aria-valuemin="0" aria-valuemax={schritte.length} aria-valuenow={fertig} aria-label={t('es.fortschritt', { n: fertig, m: schritte.length })}><span style="width: {(fertig / schritte.length) * 100}%"></span></div>
  <nav class="schritte" aria-label={t('es.schritte')} bind:this={leiste}>
    {#each schritte as x, i (x)}
      <a href={pfad(x)} aria-current={x === id ? 'step' : undefined}><span class="nr" class:ok={erledigt(x)}>{#if erledigt(x)}<Icon name="check" size={12} />{:else}{i + 1}{/if}</span>{t(`es.s.${x}` as Key)}</a>
    {/each}
  </nav>
  {#if versteckt.some((x) => x !== id)}
    <p class="small weitere" data-testid="weitere"><span class="quiet">{tz('es.weitere')}:</span> {#each versteckt.filter((x) => x !== id) as x, i (x)}{#if i}{' · '}{/if}<a href={pfad(x)}>{t(`es.s.${x}` as Key)}</a>{/each}</p>
  {/if}

  {#if !e}
    <main class="cols"><Refusal error={est.error} /></main>
  {:else}
    <main class="cols">
      <section class="ergebnis" aria-live="polite">
        <p class="label"><span class="term" use:tip={t('es.schaetzung.tip')}>{t(e.einfach.direction === 'nachzahlung' ? 'es.nachzahlung' : 'es.erstattung')}</span></p>
        {#if e.einfach.amount === null || e.einfach.amount === undefined}<EstZurueck {e} />{:else}<p class="hero" data-testid="schaetzung">{eur(String(e.einfach.amount).replace('-', ''))}</p>{/if}
        {#if id === 'personen' && e.einfach.vergleich}
          <p class="dieser">{e.einfach.vergleich}</p>
        {:else if wirkung !== null}
          <p class="dieser" data-testid="dieser"><span class="term" use:tip={t('es.dieser.tip')}>{t('es.dieser')}</span> <strong>{Number(wirkung) > 0 ? '+' : ''}{eur(wirkung)}</strong></p>
        {/if}
        <p class="small quiet">{e.schaetzung}</p>
        <a class="small" href={ERGEBNIS}>{t('es.ergebnis.open')}</a>
      </section>

      {#key id}
        <form class="flow" onsubmit={weiter}>
          <h1 tabindex="-1" bind:this={heading}>{tz(`es.s.${id}.q`)}</h1>
          <p class="quiet">{tz(`es.s.${id}.sub`)}</p>
          <Warnungen warnungen={est.warnungen} />
          <Refusal error={est.error} />

          {#if id === 'personen'}
            <ul class="plain wer">
              {#each e.persons as p (p.id)}<li><strong>{p.name}</strong></li>{/each}
              <li><span>{t('es.pe.kinder', { n: kinder.length })}</span> <a href={pfad('kinder')}>{t('es.s.kinder')}</a></li>
            </ul>
            <p class="small"><a href="#/konto/unternehmen/haushalt">{t('es.pe.konto')}</a></p>
            <EstLage />
            {#if ihr}
              <label class="field" for="person-a"><span><span class="term" use:tip={t('es.pe.person_a.tip')}>{t('es.pe.person_a')}</span></span>
                <select id="person-a" value={e.persons[0].id} onchange={(ev) => tun(() => command('tax_return.configure', { year: JAHR, person_a: ev.currentTarget.value }))}>{#each e.persons as p (p.id)}<option value={p.id}>{p.name}</option>{/each}</select>
              </label>
              <fieldset>
                <legend class="label"><span class="term" use:tip={t('es.pe.wahl.tip')}>{t('es.pe.wahl')}</span></legend>
                {#each [['zusammenveranlagung', e.result.zusammen], ['einzelveranlagung_ehegatten', null]] as const as [art, z] (art)}
                  <label class="opt" class:on={e.selected === art}>
                    <input type="radio" name="veranlagung" value={art} checked={e.selected === art} disabled={art === 'zusammenveranlagung' && !e.zusammen_moeglich} onchange={() => tun(() => command('tax_return.configure', { year: JAHR, veranlagungsart: art }))} />
                    <span><strong>{t(`es.art.${art}` as Key)}</strong><br /><span class="small">{t(`es.art.${art}.line` as Key)}</span></span>
                    <span class="num">{eur(z ? Number(z.festzusetzende_einkommensteuer) + Number(z.solidaritaetszuschlag) : Number(e.result.individually_total?.tax ?? 0))}</span>
                  </label>
                {/each}
              </fieldset>
              <p class="small">{t('es.pe.keine')}</p>
              {#if e.selected === 'einzelveranlagung_ehegatten'}
                <label class="field" for="split-35a"><span><span class="term" use:tip={t('es.pe.35a.tip')}>{t('es.pe.35a', { name: vorname(e.persons[0].name) })}</span></span>
                  <span class="eingabe"><input id="split-35a" type="number" min="0" max="100" step="1" placeholder="50" value={e.aufteilung_35a_a == null ? '' : Math.round(Number(e.aufteilung_35a_a) * 100)} onchange={(ev) => tun(() => command('tax_return.configure', { year: JAHR, aufteilung_35a_a: ev.currentTarget.value === '' ? null : String(Math.min(100, Math.max(0, Number(ev.currentTarget.value))) / 100) }))} /><span aria-hidden="true">%</span></span>
                </label>
                <button type="button" class="link-btn" onclick={() => tun(() => command('tax_return.configure', { year: JAHR, aufteilung_35a_a: null }))}>{t('es.pe.35a.haelfte')}</button>
              {/if}
              {@render merke(t('es.pe.getrennt'), true)}
            {/if}
            <fieldset>
              <legend class="label">{tz('es.pe.ausserhalb')}</legend>
              {#each e.ausserhalb_fragen as f (f.key)}
                {@const an = e.ausserhalb}
                <label class="check"><input type="checkbox" checked={an.includes(f.key)} onchange={(ev) => tun(() => command('tax_return.configure', { year: JAHR, ausserhalb: ev.currentTarget.checked ? [...an, f.key] : an.filter((x) => x !== f.key) }))} /> <span>{f.question}</span></label>
              {/each}
            </fieldset>
            {#each e.result.not_computed as n (n.topic)}
              <section class="eigen" data-topic={n.topic}>
                <p class="note">{lang() === 'de' ? n.next_step : n.next_step_en}</p>
                {#if n.entry_lines.length}
                  {@const eig = eigene(n)}
                  {#if eig.length}
                    <ul class="vals">
                      {#each eig as a (a.id)}
                        {@const w = a.werte as Eigen}
                        <li>
                          <span><span class="mono quiet">{FORM[w.form]}, {t('anl.zeile', { n: w.line })}</span> {zeileVon(n, w)?.label}{#if ihr}<span class="quiet">, {vorname(e.persons.find((p) => p.id === a.bezug)?.name ?? '')}</span>{/if} <span class="pill">{t('es.eigen.von_dir')}</span></span>
                          <span class="num">{eur(w.amount)} <button type="button" class="link-btn" onclick={() => tun(() => command('input.remove', { id: a.id }))}>{t('es.eigen.entfernen')}</button></span>
                        </li>
                      {/each}
                    </ul>
                  {/if}
                  <div class="eigen-neu" role="group" aria-label={n.form}>
                    {#if ihr}<label class="field"><span>{t('es.eigen.person')}</span><select name="person">{#each e.persons as p (p.id)}<option value={p.id}>{vorname(p.name)}</option>{/each}</select></label>{/if}
                    <fieldset class="zeile"><legend>{t('es.eigen.zeile')}</legend>{#each n.entry_lines as l, i (l.form + l.line)}<label class="check"><input type="radio" name={'zeile-' + n.topic} value={l.form + ':' + l.line} checked={i === 0} /> <span><span class="mono quiet">{FORM[l.form]}, {t('anl.zeile', { n: l.line })}</span> {l.label}</span></label>{/each}</fieldset>
                    <label class="field"><span>{t('es.eigen.betrag')}</span><input name="betrag" inputmode="decimal" autocomplete="off" onkeydown={(ev) => { if (ev.key === 'Enter') { ev.preventDefault(); eintragen(ev.currentTarget.closest('.eigen-neu')!) } }} /></label>
                    <button type="button" class="btn" onclick={(ev) => eintragen(ev.currentTarget.closest('.eigen-neu')!)}>{t('es.eigen.eintragen')}</button>
                  </div>
                {/if}
              </section>
            {/each}
            <h2 class="label">{t('es.pe.daten')}</h2>
            <div class="spalten">
              {#each e.persons as p (p.id)}
                {@const w = pw(p.id)}
                <section class="person">
                  <h3>{vorname(p.name)}</h3>
                  <label class="field" for={'pgeb-' + p.id}><span>{t('es.ki.geburt')}<span class="sr"> {p.name}</span></span><input id={'pgeb-' + p.id} type="date" value={w.geburtsdatum ?? ''} onchange={(ev) => stammSetze('person', { geburtsdatum: ev.currentTarget.value || null }, p.id)} /></label>
                  <label class="field" for={'pid-' + p.id}><span><span class="term" use:tip={t('es.pe.idnr.tip')}>{t('es.pe.idnr')}</span><span class="sr"> {p.name}</span></span><input id={'pid-' + p.id} inputmode="numeric" maxlength="14" autocomplete="off" value={w.identifikationsnummer ?? ''} onchange={(ev) => stammSetze('person', { identifikationsnummer: ev.currentTarget.value.replace(/\s/g, '') || null }, p.id)} /></label>
                  <label class="field" for={'prel-' + p.id}><span><span class="term" use:tip={t('es.pe.religion.tip')}>{t('es.pe.religion')}</span><span class="sr"> {p.name}</span></span><select id={'prel-' + p.id} value={w.religion ?? ''} onchange={(ev) => { const r = ev.currentTarget.value || null; stammSetze('person', { religion: r, kirchensteuerpflichtig: !!r && r !== '11' }, p.id) }}><option value="" disabled>{t('es.pe.religion.offen')}</option>{#each RELIGION as r (r)}<option value={r}>{t(`es.pe.rel.${r}` as Key)}</option>{/each}</select></label>
                </section>
              {/each}
            </div>
            {#if ihr}
              <label class="field" for="heirat"><span>{t('es.pe.heirat')}</span><input id="heirat" type="date" value={String((stamm(e, 'ehe')?.werte as { verheiratet_am?: string } | undefined)?.verheiratet_am ?? '')} onchange={(ev) => ev.currentTarget.value && stammSetze('ehe', { verheiratet_am: ev.currentTarget.value })} /></label>
            {/if}
            <label class="field" for="iban"><span>{t('es.pe.iban')}</span><input id="iban" class="mono" autocomplete="off" value={konto.iban} onchange={(ev) => kontoSetze(ev.currentTarget.value, konto.bic, konto.inhaber)} /></label>
            {#if auslaendisch}
              <label class="field" for="bic"><span><span class="term" use:tip={t('es.pe.bic.tip')}>{t('es.pe.bic')}</span></span><input id="bic" class="mono" autocomplete="off" maxlength="11" value={konto.bic} onchange={(ev) => kontoSetze(konto.iban, ev.currentTarget.value, konto.inhaber)} /></label>
            {/if}
            {#if ihr && konto.iban}
              <fieldset class="wahl" data-frage="kontoinhaber">
                <legend>{t('es.pe.inhaber')}</legend>
                {#each e.persons as p (p.id)}<label class="check"><input type="radio" name="kontoinhaber" checked={konto.inhaber.length === 1 && konto.inhaber[0] === p.id} onchange={() => kontoSetze(konto.iban, konto.bic, [p.id])} /> {p.name}</label>{/each}
                <label class="check"><input type="radio" name="kontoinhaber" checked={konto.inhaber.length === 2} onchange={() => kontoSetze(konto.iban, konto.bic, e!.persons.map((p) => p.id))} /> {t('es.pe.inhaber.beide')}</label>
              </fieldset>
            {/if}
          {:else if id === 'arbeit'}
            <div class="spalten">
              {#each e.persons as p (p.id)}
                {@const a = lsb(p.id)}
                <section class="person">
                  <h2>{vorname(p.name)}</h2>
                  {#if a?.beleg_ids.length}
                    {@const neu = e.belege.find((b) => b.angabe_id === a.id)?.read.some((g) => !g.uebernommen)}
                    <p><span class="status {neu ? 'attn' : 'an'}">{t(neu ? 'es.ar.gelesen' : 'es.ar.abgelegt')}</span> <a href={'#/belege/' + a.beleg_ids[0]}>{t(neu ? 'es.ar.pruefen' : 'es.ansehen')}</a></p>
                  {:else}
                    <label class="ablage small"><Icon name="hochladen" size={16} /> {t('es.ar.drop', { name: vorname(p.name) })}<input class="sr" type="file" accept="application/pdf,image/*" onchange={(ev) => belegZu('lohnsteuerbescheinigung', p.id, ev.currentTarget.files)} /></label>
                    <p class="small quiet">{t('es.ar.oder')}</p>
                  {/if}
                  {#each LSB as [k, n] (k)}{@render geldfeld(`${k}:${p.id}`, 'lsb.' + n, a, (v) => setze('lohnsteuerbescheinigung', p.id, { [k]: v }), p.name)}{/each}
                  {#if offen(e, 'mehrere_arbeitgeber_zeitgleich', p.id) || feld(arbeit(p.id), 'zeitgleich_mehrere_arbeitgeber')}
                    {@render janein('zeitgleich-' + p.id, punkt(e, 'mehrere_arbeitgeber_zeitgleich', p.id)?.text ?? t('es.frage'), feld(arbeit(p.id), 'zeitgleich_mehrere_arbeitgeber'), (v) => setze('arbeit', p.id, { zeitgleich_mehrere_arbeitgeber: v }))}
                  {/if}
                </section>
              {/each}
            </div>
            <p class="small">{t('es.ar.finanzamt')}</p>
          {:else if id === 'wege'}
            <div class="spalten">
              {#each e.persons as p (p.id)}
                {@const a = arbeit(p.id)}
                <section class="person">
                  <h2>{vorname(p.name)}</h2>
                  {@render zahlfeld(`km:${p.id}`, 'km', feld(a, 'entfernung_km'), (x) => setze('arbeit', p.id, { entfernung_km: x }), 'km', p.name)}
                  {@render zahlfeld(`tage:${p.id}`, 'tageBetrieb', feld(a, 'arbeitstage'), (x) => setze('arbeit', p.id, { arbeitstage: x }), t('es.tage'), p.name)}
                  <label class="check"><input type="checkbox" checked={feld(a, 'kraftwagen') !== 'false'} onchange={(ev) => setze('arbeit', p.id, { kraftwagen: ev.currentTarget.checked })} /> <span class="term" use:tip={t('es.f.pkw.tip')}>{t('es.f.pkw')}</span><span class="sr"> {p.name}</span></label>
                  <!-- Once the days for both sides are stored, they alone count: the older field would disagree. -->
                  {#if !hoGesetzt[p.id]}{@render zahlfeld(`ho:${p.id}`, 'tageHomeoffice', feld(a, 'tage_zu_hause'), (x) => setze('arbeit', p.id, { tage_zu_hause: x }), t('es.tage'), p.name)}{/if}
                  <HomeOfficeDays person={p.id} jahr={e.year} onsaved={laden} klappbar ongesetzt={(x) => (hoGesetzt[p.id] = x)} />
                  {#if Number(feld(a, 'arbeitstage')) > 0}
                    <label class="check"><input type="checkbox" checked={roh(a, 'meeting_point') === 'true'} onchange={(ev) => setze('arbeit', p.id, { meeting_point: ev.currentTarget.checked })} /> <span class="term" use:tip={t('es.f.sammelpunkt.tip')}>{t('es.f.sammelpunkt')}</span><span class="sr"> {p.name}</span></label>
                    <label class="field" for={'ziel-' + p.id}><span><span class="term" use:tip={t('es.f.workplace.tip')}>{t('es.f.workplace')}</span><span class="sr"> {p.name}</span></span><input id={'ziel-' + p.id} autocomplete="off" value={roh(a, 'workplace')} onchange={(ev) => setze('arbeit', p.id, { workplace: ev.currentTarget.value.trim() || null })} /></label>
                  {/if}
                </section>
              {/each}
            </div>
            {@render merke(t('es.we.staette'), true)}
          {:else if id === 'arbeitsmittel'}
            <div class="spalten">
              {#each e.persons as p (p.id)}
                {@const a = arbeit(p.id)}
                <section class="person">
                  <h2>{vorname(p.name)}</h2>
                  {#each ['arbeitsmittel', 'fortbildung', 'kontofuehrung', 'weitere_werbungskosten'] as k (k)}{@render geldfeld(`${k}:${p.id}`, k, a, (v) => setze('arbeit', p.id, { [k]: v }), p.name)}{/each}
                </section>
              {/each}
            </div>
            {@render merke(t('es.am.anteil'))}
          {:else if id === 'vorsorge'}
            <table class="tbl">
              <caption class="label">{t('es.vo.aus')}</caption>
              <thead><tr><th scope="col">{t('es.vo.nummer')}</th>{#each e.persons as p (p.id)}<th scope="col" class="num">{vorname(p.name)}</th>{/each}</tr></thead>
              <tbody>
                {#each LSB.slice(4) as [k, n] (k)}<tr><th scope="row"><span class="term" use:tip={t(`es.f.lsb.${n}.tip` as Key)}>{t(`es.f.lsb.${n}` as Key)}</span></th>{#each e.persons as p (p.id)}<td class="num">{eur(String((lsb(p.id)?.werte as Record<string, string> | undefined)?.[k] ?? 0))}</td>{/each}</tr>{/each}
              </tbody>
            </table>
            <p class="small"><a href={pfad('arbeit')}>{t('es.vo.aendern')}</a></p>
            {#each e.persons as p (p.id)}
              {#if offen(e, 'vorsorge_zuschuss_frage', p.id) || feld(vorsorge(p.id), 'zuschuss')}
                {@render janein('zuschuss-' + p.id, (ihr ? p.name + ': ' : '') + (punkt(e, 'vorsorge_zuschuss_frage', p.id)?.text ?? t('es.frage')), feld(vorsorge(p.id), 'zuschuss'), (v) => setze('vorsorge', p.id, { zuschuss: v }))}
              {/if}
            {/each}
            {@render geldfeld('betrag:sonstige', 'haftpflicht', aufwand('sonstige_vorsorge'), (v) => setze('aufwand', null, { betrag: v }, 'sonstige_vorsorge'))}
            {#if hat(aufwand('sonstige_vorsorge'))}
              {@render wahl('versicherung', t('es.vo.art'), VERSICHERUNG, 'es.vo.art', roh(aufwand('sonstige_vorsorge'), 'insurance'), (v) => setze('aufwand', null, { insurance: v }, 'sonstige_vorsorge'))}
            {/if}
            {@render merke(t('es.vo.nicht'))}
          {:else if id === 'kinder'}
            {#each kinder as k (k.id)}
              {@const w = k.werte as KindWerte}
              <section class="person">
                <h2>{w.name}</h2>
                <label class="field" for={'geb-' + k.id}><span>{t('es.ki.geburt')}<span class="sr"> {w.name}</span></span><input id={'geb-' + k.id} type="date" value={(w as { geburtsdatum?: string }).geburtsdatum ?? ''} onchange={(ev) => tun(() => command('private.set_master_record', { id: k.id, kind: 'kind', werte: { ...w, geburtsdatum: ev.currentTarget.value || null } }))} /></label>
                {@render zahlfeld(`monate:${k.id}`, 'monate', String(w.monate ?? 12), (x) => tun(() => command('private.set_master_record', { id: k.id, kind: 'kind', werte: { ...w, monate: Math.min(12, x) } })), t('es.monate'), w.name)}
                <label class="field" for={'fk-' + k.id}><span><span class="term" use:tip={t('es.ki.familienkasse.tip')}>{t('es.ki.familienkasse')}</span><span class="sr"> {w.name}</span></span><input id={'fk-' + k.id} autocomplete="off" value={w.family_benefits_office ?? ''} onchange={(ev) => stammSetze('kind', { family_benefits_office: ev.currentTarget.value.trim() || null }, undefined, k.id)} /></label>
                {@render wahl('verhaeltnis-' + k.id, tz('es.ki.verhaeltnis', { name: w.name }), VERHAELTNIS, 'es.ki.v', w.relation ?? '', (v) => stammSetze('kind', { relation: v }, undefined, k.id))}
                {#if !ihr && w.relation && w.relation !== 'foster'}
                  {@const fall = andereWahl[k.id] ?? anderer(w)}
                  {@render wahl('anderer-' + k.id, t('es.ki.andere', { name: w.name }), ['name', 'tod', 'unbekannt'], 'es.ki.a', fall, (v) => ((andereWahl[k.id] = v), v === 'name' ? stammSetze('kind', { other_parent_unknown: false, other_parent_died_on: null }, undefined, k.id) : v === 'unbekannt' ? stammSetze('kind', { other_parent_unknown: true, other_parent_died_on: null }, undefined, k.id) : stammSetze('kind', { other_parent_unknown: false }, undefined, k.id)))}
                  {#if fall === 'name'}
                    <label class="field" for={'ap-' + k.id}><span>{t('es.ki.andere.name')}<span class="sr"> {t('es.ki.andere', { name: w.name })}</span></span><input id={'ap-' + k.id} autocomplete="off" value={w.other_parent ?? ''} onchange={(ev) => stammSetze('kind', { other_parent: ev.currentTarget.value.trim() || null }, undefined, k.id)} /></label>
                  {:else if fall === 'tod'}
                    <label class="field" for={'at-' + k.id}><span>{t('es.ki.a.tag')}<span class="sr"> {t('es.ki.andere', { name: w.name })}</span></span><input id={'at-' + k.id} type="date" value={w.other_parent_died_on ?? ''} onchange={(ev) => stammSetze('kind', { other_parent_died_on: ev.currentTarget.value || null }, undefined, k.id)} /></label>
                  {/if}
                {/if}
                <button type="button" class="btn" onclick={() => tun(() => command('private.remove_master_record', { id: k.id }))}>{t('es.ki.entfernen', { name: w.name })}</button>
              </section>
            {/each}
            <div class="neu">
              <label class="field" for="kind-name"><span>{t('es.ki.name')}</span><input id="kind-name" autocomplete="off" /></label>
              <button type="button" class="btn" onclick={() => { const el = document.getElementById('kind-name') as HTMLInputElement; const name = el.value.trim(); if (name) tun(() => command('private.set_master_record', { kind: 'kind', werte: { name } })).then(() => (el.value = '')) }}>{t('es.ki.hinzu')}</button>
            </div>
            {#each ['kinderbetreuung_ohne_kind', 'kinderbetreuung_alter'] as c (c)}{#if offen(e, c)}<p class="note attn" data-frage={c}><span class="status attn">{t('es.frage')}</span> {e.offene_punkte.find((x) => x.code === c)?.text}</p>{/if}{/each}
            {#if kinder.length && aufwand('kinderbetreuung')}
              <label class="field" for="kibe-kind"><span>{t('es.ki.fuer')}</span>
                <select id="kibe-kind" value={feld(aufwand('kinderbetreuung'), 'kind')} onchange={(ev) => setze('aufwand', null, { kind: ev.currentTarget.value || null }, 'kinderbetreuung')}><option value=""></option>{#each kinder as k (k.id)}<option value={k.id}>{(k.werte as { name: string }).name}</option>{/each}</select>
              </label>
            {/if}
            {@render geldfeld('betrag:kibe', 'hort', aufwand('kinderbetreuung'), (v) => setze('aufwand', null, { betrag: v }, 'kinderbetreuung'))}
            <label class="check"><input type="checkbox" checked={feld(aufwand('kinderbetreuung'), 'ueberweisung') !== 'false'} onchange={(ev) => setze('aufwand', null, { ueberweisung: ev.currentTarget.checked }, 'kinderbetreuung')} /> <span>{t('es.f.ueberweisung')}</span></label>
            {#if hat(aufwand('kinderbetreuung'))}
              {@const kb = aufwand('kinderbetreuung')}
              <label class="field" for="kibe-anbieter"><span>{t('es.ki.anbieter')}</span><input id="kibe-anbieter" autocomplete="off" value={roh(kb, 'provider')} onchange={(ev) => setze('aufwand', null, { provider: ev.currentTarget.value.trim() || null }, 'kinderbetreuung')} /></label>
              <div class="zeitraum">
                <label class="field" for="kibe-von"><span>{t('es.ki.von')}</span><input id="kibe-von" type="date" min={`${e.year}-01-01`} max={`${e.year}-12-31`} value={roh(kb, 'from')} onchange={(ev) => setze('aufwand', null, { from: ev.currentTarget.value || null }, 'kinderbetreuung')} /></label>
                <label class="field" for="kibe-bis"><span>{t('es.ki.bis')}</span><input id="kibe-bis" type="date" min={`${e.year}-01-01`} max={`${e.year}-12-31`} value={roh(kb, 'to')} onchange={(ev) => setze('aufwand', null, { to: ev.currentTarget.value || null }, 'kinderbetreuung')} /></label>
              </div>
            {/if}
            {@render merke(t('es.ki.vor'))}
            {@render merke(t('es.ki.fall'), true)}
          {:else if id === 'spenden'}
            {@render geldfeld('betrag:spende', 'spenden', aufwand('spende'), (v) => setze('aufwand', null, { betrag: v }, 'spende'))}
            {#if hat(aufwand('spende'))}
              {@render wahl('empfaenger', t('es.sp.empfaenger'), EMPFAENGER, 'es.sp.empfaenger', roh(aufwand('spende'), 'recipient'), (v) => setze('aufwand', null, { recipient: v }, 'spende'))}
            {/if}
            <div class="spalten">
              {#each e.persons as p (p.id)}
                {@render geldfeld(`kirchensteuer_gezahlt:${p.id}`, 'kirchensteuer', vorsorge(p.id), (v) => setze('vorsorge', p.id, { kirchensteuer_gezahlt: v }), p.name)}
              {/each}
            </div>
            {@render merke(t('es.sp.weitere'))}
          {:else if id === 'haushalt'}
            {#each [['haushaltsnahe_dienstleistung', 'haushaltsnah'], ['handwerker', 'handwerker']] as const as [art, k] (art)}
              {@render geldfeld(`betrag:${art}`, k, aufwand(art), (v) => setze('aufwand', null, { betrag: v }, art))}
              <label class="check"><input type="checkbox" checked={feld(aufwand(art), 'ueberweisung') !== 'false'} onchange={(ev) => setze('aufwand', null, { ueberweisung: ev.currentTarget.checked }, art)} /> <span>{t('es.f.ueberweisung')}</span><span class="sr"> {t(`es.f.${k}` as Key)}</span></label>
            {/each}
            {@render merke(t('es.ha.vor'))}
            {@render merke(t('es.ha.fall'), true)}
          {:else if id === 'agb'}
            {@render geldfeld('betrag:krankheit', 'krankheit', aufwand('krankheitskosten'), (v) => setze('aufwand', null, { betrag: v }, 'krankheitskosten'))}
            {@render merke(t('es.ag.fall'), true)}
            {@render merke(t('es.ag.ohne'))}
          {:else if id === 'kapital'}
            {#each e.persons as p (p.id)}
              {@const kv = alle('kapitalvermoegen', p.id)[0]}
              <section class="person" data-testid={'kap-' + p.id}>
                {#if ihr}<h2>{p.name}</h2>{/if}
                {#each alle('steuerbescheinigung', p.id) as a (a.id)}
                  <fieldset class="karte">
                    <legend class="label">{t('es.ka.bescheinigung')} {roh(a, 'issuer')}</legend>
                    <label class="field" for={kid('issuer-' + a.id)}><span>{t('es.ka.bank')}</span><input id={kid('issuer-' + a.id)} autocomplete="off" value={roh(a, 'issuer')} onchange={(ev) => andern(a, { issuer: ev.currentTarget.value.trim() })} /></label>
                    {#each BESCHEINIGUNG as k (k)}
                      {@render geldfeld(`${k}:${a.id}`, 'ka.' + k, a, (v) => andern(a, { [k]: v }), p.name)}
                      {#if k === 'verlust_aktien'}<label class="check"><input type="checkbox" checked={roh(a, 'verlustbescheinigung') === 'true'} onchange={(ev) => andern(a, { verlustbescheinigung: ev.currentTarget.checked })} /> <span>{t('es.ka.vb')}</span></label>{/if}
                    {/each}
                    <button type="button" class="btn" onclick={() => tun(() => command('input.remove', { id: a.id }))}>{t('es.ka.entfernen')}<span class="sr"> {t('es.ka.bescheinigung')} {roh(a, 'issuer')}</span></button>
                  </fieldset>
                {/each}
                <button type="button" class="btn" onclick={() => neu('steuerbescheinigung', p.id, {})}>{t('es.ka.hinzu')}<span class="sr"> {p.name}</span></button>

                <h3 class="label">{t('es.ka.ausland')}</h3>
                {#each alle('foreign_capital_income', p.id) as a (a.id)}
                  {@const w = a.werte as { kind: string; amount: string; rate?: string | null; acquisition?: Umger | null; quellensteuer?: string | null; ermaessigungsanspruch?: string | null }}
                  {@const verkauf = w.kind === 'share_sale' || w.kind === 'other_sale'}
                  <fieldset class="karte">
                    {@render wahl('art-' + a.id, t('es.ka.art'), AUSLAND, 'es.ka.art', w.kind, (v) => andern(a, { kind: v, ...(v === 'share_sale' || v === 'other_sale' ? {} : { acquisition: null }) }))}
                    <label class="field" for={kid('amt-' + a.id)}><span>{t(verkauf ? 'es.ka.erloes' : 'es.ka.betrag')}</span><input id={kid('amt-' + a.id)} inputmode="decimal" autocomplete="off" value={feld(a, 'amount')} onchange={(ev) => andern(a, { amount: betrag(ev.currentTarget.value) })} /></label>
                    <label class="field" for={kid('rate-' + a.id)}><span><span class="term" use:tip={t('es.ka.kurs.tip')}>{t('es.ka.kurs')}</span></span><input id={kid('rate-' + a.id)} inputmode="decimal" autocomplete="off" value={rateText(w.rate)} onchange={(ev) => andern(a, { rate: rate(ev.currentTarget.value) })} /></label>
                    {#if verkauf}
                      <label class="field" for={kid('acq-' + a.id)}><span>{t('es.ka.anschaffung')}</span><input id={kid('acq-' + a.id)} inputmode="decimal" autocomplete="off" value={zahlText(w.acquisition?.amount)} onchange={(ev) => andern(a, { acquisition: ev.currentTarget.value.trim() ? { amount: betrag(ev.currentTarget.value), rate: w.acquisition?.rate ?? null } : null })} /></label>
                      {#if w.acquisition}<label class="field" for={kid('acqr-' + a.id)}><span>{t('es.ka.anschaffung.kurs')}</span><input id={kid('acqr-' + a.id)} inputmode="decimal" autocomplete="off" value={rateText(w.acquisition.rate)} onchange={(ev) => andern(a, { acquisition: { ...w.acquisition, rate: rate(ev.currentTarget.value) } })} /></label>{/if}
                    {:else}
                      <label class="field" for={kid('qst-' + a.id)}><span>{t('es.ka.qst')}</span><input id={kid('qst-' + a.id)} inputmode="decimal" autocomplete="off" value={zahlText(w.quellensteuer)} onchange={(ev) => andern(a, { quellensteuer: kurs(ev.currentTarget.value) })} /></label>
                      {#if w.quellensteuer}<label class="field" for={kid('erm-' + a.id)}><span>{t('es.ka.erm')}</span><input id={kid('erm-' + a.id)} inputmode="decimal" autocomplete="off" value={zahlText(w.ermaessigungsanspruch)} onchange={(ev) => andern(a, { ermaessigungsanspruch: kurs(ev.currentTarget.value) })} /></label>{/if}
                    {/if}
                    <button type="button" class="btn" onclick={() => tun(() => command('input.remove', { id: a.id }))}>{t('es.ka.entfernen')}<span class="sr"> {t(`es.ka.art.${w.kind}` as Key)}</span></button>
                  </fieldset>
                {/each}
                <button type="button" class="btn" onclick={() => neu('foreign_capital_income', p.id, { kind: 'dividend', amount: '0' })}>{t('es.ka.ausland.hinzu')}<span class="sr"> {p.name}</span></button>

                <h3 class="label">{t('es.ka.antraege')}</h3>
                <label class="check"><input type="checkbox" checked={roh(kv, 'guenstigerpruefung') === 'true'} onchange={(ev) => (kv ? andern(kv, { guenstigerpruefung: ev.currentTarget.checked }) : neu('kapitalvermoegen', p.id, { guenstigerpruefung: ev.currentTarget.checked }))} /> <span class="term" use:tip={t('es.ka.z4.tip')}>{t('es.ka.z4')}</span></label>
                {@render wahl('z5-' + p.id, t('es.ka.z5'), ['auto', 'ja', 'nein'], 'es.ka.z5', z5(kv), (v) => { const x = { ueberpruefung: v === 'auto' ? null : v === 'ja' }; return kv ? andern(kv, x) : neu('kapitalvermoegen', p.id, x) })}
                {#each VORTRAG as k (k)}
                  {@render geldfeld(`${k}:${p.id}`, 'ka.' + k, kv, (v) => (kv ? andern(kv, { [k]: v }) : neu('kapitalvermoegen', p.id, { [k]: v })), p.name)}
                {/each}
              </section>
            {/each}
            {#each e.offene_punkte.filter((x) => x.code.startsWith('kap_')) as x (x.code + (x.person ?? ''))}<p class="note attn" data-frage={x.code}><span class="status attn">{t('es.frage')}</span> {x.text}</p>{/each}
            {@const r = gewaehlt(e)}
            {#if r?.kapital_guenstigerpruefung}
              {@const g = r.kapital_guenstigerpruefung}
              <p class="note" data-testid="guenstiger">{t('es.ka.guenstiger', { tarif: eur(g.tariflich_gesamt), abg: eur(g.abgeltend_gesamt) })} {t(g.tariflich ? 'es.ka.guenstiger.ja' : 'es.ka.guenstiger.nein')}</p>
            {/if}
            <p class="small"><a href="#/privat/est/anlagen/kap">{t('anl.oeffnen', { anlage: 'KAP' })}</a></p>
          {:else}
            <EstAbruf {e} />
            <ul class="plain liste">
              {#each e.abschnitte.filter((a) => a.abschnitt !== 'pruefung') as a (a.abschnitt)}
                <li><span>{t(`es.s.${a.abschnitt}` as Key)}</span><span class="status {a.done ? 'an' : 'attn'}">{t(a.done ? 'es.pr.fertig' : 'es.pr.offen')}</span><a href={(SCHRITTE as readonly string[]).includes(a.abschnitt) ? pfad(a.abschnitt) : '#/privat/est/anlagen'}>{t(a.done ? 'es.aendern' : 'es.oeffnen')}</a></li>
              {/each}
            </ul>
            {#if e.belege.some((b) => !b.da)}
              <h2 class="label">{t('eb.title')}</h2>
              <ul class="plain liste">{#each e.belege.filter((b) => !b.da) as b (b.angabe_id)}<li><span>{t('eb.fehlt', { was: b.kind })}</span><a href="#/belege">{t('es.oeffnen')}</a></li>{/each}</ul>
            {/if}
            <p class="small">{t('es.pr.punkte')} <a href={ERGEBNIS}>{t('es.ergebnis.open')}</a></p>
          {/if}

          <p class="small quellen">{t(QUELLEN[id].length > 1 ? 'es.quellen' : 'es.quelle')}: {#each QUELLEN[id] as k, i (k)}{#if i}{' · '}{/if}<Quelle kb={KB[k]} label={false} />{/each}</p>

          <div class="weiter">
            {#if nr > 0}<a class="btn large" href={pfad(schritte[nr - 1])}><Icon name="back" size={16} />{t('es.zurueck')}</a>{:else}<a class="btn large" href="#/startseite"><Icon name="back" size={16} />{t('nav.startseite')}</a>{/if}
            <button class="btn primary large">{t(id === 'pruefung' ? 'es.ergebnis.open' : 'es.weiter')}</button>
          </div>
        </form>
      {/key}
    </main>
  {/if}
</div>

<style>
  .frame {
    min-height: 100vh;
  }
  .top {
    display: flex;
    flex-wrap: wrap;
    gap: var(--s2) var(--s4);
    align-items: center;
    justify-content: space-between;
    padding: var(--s3) clamp(var(--s4), 5vw, var(--s7));
    border-bottom: var(--hairline);
  }
  .wordmark {
    display: inline-flex;
    gap: var(--s2);
    align-items: center;
    font-weight: var(--fw-semibold);
  }
  .fortschritt {
    height: 4px;
    background: var(--line);
  }
  .fortschritt span {
    display: block;
    height: 100%;
    background: var(--accent);
  }
  .schritte {
    display: flex;
    gap: var(--s1);
    overflow-x: auto;
    padding: var(--s2) clamp(var(--s4), 5vw, var(--s7));
    border-bottom: var(--hairline);
  }
  .schritte a {
    display: inline-flex;
    gap: var(--s2);
    align-items: center;
    padding: var(--s2) var(--s3);
    border-radius: 6px;
    white-space: nowrap;
    color: inherit;
    text-decoration: none;
    font-size: var(--fs-sm);
  }
  .schritte a[aria-current] {
    background: var(--surface-2, var(--line));
    font-weight: var(--fw-semibold);
  }
  .weitere {
    padding: var(--s2) clamp(var(--s4), 5vw, var(--s7));
    margin: 0;
  }
  .nr {
    display: inline-grid;
    place-items: center;
    width: 20px;
    height: 20px;
    border-radius: 50%;
    border: var(--hairline);
    font-size: 11px;
  }
  .nr.ok {
    background: var(--accent);
    border-color: var(--accent);
    color: var(--on-accent, #fff);
  }
  .cols {
    display: grid;
    grid-template-columns: minmax(0, 1fr) 300px;
    gap: var(--s6);
    max-width: 1100px;
    margin: 0 auto;
    padding: var(--s6) clamp(var(--s4), 5vw, var(--s7)) var(--s8);
  }
  .ergebnis {
    order: 2;
    position: sticky;
    top: var(--s4);
    align-self: start;
    display: grid;
    gap: var(--s2);
    padding: var(--s4);
    border: var(--hairline);
    border-radius: 8px;
  }
  .ergebnis p {
    margin: 0;
  }
  .hero {
    font-size: var(--fs-xl, 1.75rem);
    font-weight: var(--fw-semibold);
  }
  .flow {
    display: grid;
    gap: var(--s4);
    min-width: 0;
  }
  .flow h1 {
    margin: 0;
  }
  .spalten {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(240px, 1fr));
    gap: var(--s5);
  }
  .person {
    display: grid;
    gap: var(--s3);
    align-content: start;
    /* Its fields fit the column: a wide one (the date input) may not widen it. */
    grid-template-columns: minmax(0, 1fr);
    min-width: 0;
  }
  .person h2 {
    margin: 0;
    font-size: var(--fs-md);
  }
  .karte {
    display: grid;
    gap: var(--s3);
    border: var(--hairline);
    border-radius: 8px;
    padding: var(--s3) var(--s4) var(--s4);
    margin: 0;
  }
  .karte .btn {
    justify-self: start;
  }
  .eingabe {
    display: flex;
    gap: var(--s2);
    align-items: center;
  }
  .eingabe input {
    flex: 1;
    min-width: 0;
    text-align: right;
  }
  .ablage {
    display: flex;
    gap: var(--s2);
    align-items: center;
    padding: var(--s3);
    border: 1px dashed var(--line-strong, var(--line));
    border-radius: 8px;
    cursor: pointer;
  }
  .opt {
    display: grid;
    grid-template-columns: auto minmax(0, 1fr) auto;
    gap: var(--s3);
    align-items: start;
    padding: var(--s3);
    border: var(--hairline);
    border-radius: 8px;
    margin-bottom: var(--s2);
  }
  .opt.on {
    border-color: var(--accent);
  }
  fieldset {
    border: 0;
    margin: 0;
    padding: 0;
    display: grid;
    gap: var(--s2);
  }
  .plain {
    list-style: none;
    margin: 0;
    padding: 0;
  }
  .liste li,
  .wer li {
    display: flex;
    flex-wrap: wrap;
    gap: var(--s2) var(--s4);
    justify-content: space-between;
    padding: var(--s2) 0;
    border-bottom: var(--hairline);
  }
  .tbl {
    width: 100%;
    border-collapse: collapse;
  }
  .tbl th,
  .tbl td {
    padding: var(--s2) var(--s1);
    border-bottom: var(--hairline);
    text-align: left;
    font-weight: normal;
  }
  .tbl caption {
    text-align: left;
  }
  .tbl .num {
    text-align: right;
  }
  .neu {
    display: flex;
    flex-wrap: wrap;
    gap: var(--s3);
    align-items: end;
  }
  .frage {
    display: flex;
    flex-wrap: wrap;
    gap: var(--s2) var(--s4);
  }
  .frage legend {
    margin-bottom: var(--s2);
  }
  .merke {
    margin: 0;
  }
  .wahl legend {
    margin-bottom: var(--s2);
    font-weight: var(--fw-semibold);
  }
  .zeitraum {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(150px, 1fr));
    gap: var(--s3);
  }
  .weiter {
    display: flex;
    flex-wrap: wrap;
    gap: var(--s3);
    justify-content: space-between;
  }
  .eigen {
    display: grid;
    gap: var(--s3);
    margin-bottom: var(--s5);
  }
  .eigen .vals {
    list-style: none;
    margin: 0;
    padding: 0;
  }
  .eigen .vals li {
    display: grid;
    grid-template-columns: minmax(0, 1fr) auto;
    gap: var(--s1) var(--s4);
    padding: var(--s2) 0;
    border-bottom: var(--hairline);
  }
  .eigen-neu {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(180px, 1fr));
    gap: var(--s3);
    align-items: end;
  }
  .eigen-neu select {
    max-width: 100%;
  }
  /* The line names are long: the lines as a list over the whole row, each label wrapping. */
  .eigen-neu .zeile {
    grid-column: 1 / -1;
    display: grid;
    gap: var(--s2);
    border: 0;
    padding: 0;
    margin: 0;
  }
  /* The fields' bottom margin would lift them above the button that aligns to the row's end. */
  .eigen-neu .field {
    margin-bottom: 0;
  }
  .eigen-neu .btn {
    min-height: 38px;
  }
  @media (max-width: 860px) {
    .cols {
      grid-template-columns: minmax(0, 1fr);
      padding-top: var(--s4);
    }
    .ergebnis {
      order: 0;
      position: static;
    }
    .weiter .btn {
      flex: 1 1 100%;
      justify-content: center;
    }
  }
</style>
