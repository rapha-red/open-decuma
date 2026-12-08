<script lang="ts">
  // Result of the Einkommensteuererklärung, simple by default. "Einfach": one sentence with one
  // figure, four lines that open one level, the next step, the Hinweise, the comparison in one
  // sentence; no scheme, no line numbers, no paragraphs. "Im Detail": the scheme of R 2 EStR as a
  // tree, each position with norm, source and Belege; the comparison table and the open points;
  // one tree per Person with Einzelveranlagung. Every figure is the instance's estimate.
  import { app } from '../lib/app.svelte'
  import { t } from '../lib/i18n.svelte'
  import { tip } from '../lib/tip'
  import type { Key } from '../lib/strings'
  import { est, laden, eur, ohneNorm, naechster, meldungenLesen, imDetail, setDetail, zwei, vorname, KB, type KbDok, type Rechnung, type EstMeldung } from '../lib/est.svelte'
  import Naechster from '../lib/Naechster.svelte'
  import EstTabs from '../lib/EstTabs.svelte'
  import Refusal from '../lib/Refusal.svelte'
  import Quelle from '../lib/Quelle.svelte'
  import EstHinweise from '../lib/EstHinweise.svelte'
  import EstZurueck from '../lib/EstZurueck.svelte'

  let ms = $state<EstMeldung[]>([])
  laden().then((e) => e && meldungenLesen(e).then((x) => (ms = x), () => {}))
  const e = $derived(est.e)
  let detail = $state(imDetail(app.profi))
  const ansicht = (on: boolean) => (setDetail(on), (detail = on))
  let alle = $state(false)
  const n = $derived(e ? naechster(e, ms, t as never) : null)
  const EIGEN = ['abschnitt_offen', 'beleg_fehlt', 'hinweis_offen']
  const punkte = $derived(e?.offene_punkte.filter((p) => !EIGEN.includes(p.code)) ?? [])

  type Pos = { id: string; op: string; betrag: string | number; norm?: string; kb?: KbDok; anlage?: string; belege?: string[]; teile?: Pos[]; name?: string; vermerk?: string }
  const z = (x: unknown) => Number(x ?? 0)
  function baum(r: Rechnung): Pos[] {
    const P = e!.persons
    const einkuenfte: Pos[] = r.einkuenfte.flatMap((k, i) => {
      const name = vorname(P[r.personen[i]]?.name ?? '')
      const pid = P[r.personen[i]]?.id
      const lsb = e!.belege.filter((b) => b.belegart === 'lohnsteuerbescheinigung' && e!.angaben.find((a) => a.id === b.angabe_id)?.bezug === pid)
      return [
        { id: 'nsa', op: '+', betrag: k.nichtselbstaendig, norm: '§ 19 EStG', kb: 'n' as KbDok, name, belege: lsb.map((b) => b.angabe_id) },
        { id: 'selbst', op: '+', betrag: k.selbstaendig, norm: '§ 18 EStG', kb: 'sg' as KbDok, name, anlage: 's' },
        { id: 'gewerbe', op: '+', betrag: k.gewerbe, norm: '§ 15 EStG', kb: 'sg' as KbDok, name, anlage: 'g' },
        { id: 'vermietung', op: '+', betrag: k.vermietung, norm: '§ 21 EStG', kb: 'v' as KbDok, name, anlage: 'v' },
        { id: 'sonstige', op: '+', betrag: k.sonstige, norm: '§ 22 EStG', kb: 'r' as KbDok, name, anlage: 'r' },
        { id: 'kapital', op: '+', betrag: k.kapital, norm: '§ 20 EStG, § 32d Abs. 6 EStG', kb: 'kap' as KbDok, name, anlage: 'kap' },
      ].filter((p) => z(p.betrag) !== 0 || p.id === 'nsa')
    })
    const sa = r.sonderausgaben
    return [
      { id: 'summe', op: '=', betrag: r.summe_der_einkuenfte, norm: '§ 2 Abs. 1 bis 3 EStG', kb: 'ueberblick', teile: einkuenfte },
      { id: 'gde', op: '=', betrag: r.gesamtbetrag_der_einkuenfte, norm: '§ 2 Abs. 3 EStG', kb: 'ueberblick' },
      {
        id: 'sa', op: '−', betrag: sa.summe, norm: '§§ 10, 10b, 10c EStG', kb: 'sa',
        teile: [
          { id: 'av', op: '+', betrag: sa.altersvorsorge, norm: '§ 10 Abs. 1 Nr. 2, Abs. 3 EStG', kb: 'sa' as KbDok },
          { id: 'sonstige_vorsorge', op: '+', betrag: sa.sonstige_vorsorge, norm: '§ 10 Abs. 1 Nr. 3a, Abs. 4 EStG', kb: 'sa' as KbDok },
          { id: 'kibe', op: '+', betrag: sa.kinderbetreuung, norm: '§ 10 Abs. 1 Nr. 5 EStG', kb: 'sa' as KbDok },
          { id: 'spenden', op: '+', betrag: sa.spenden, norm: '§ 10b Abs. 1 EStG', kb: 'sa' as KbDok },
          { id: 'kist', op: '+', betrag: sa.kirchensteuer, norm: '§ 10 Abs. 1 Nr. 4 EStG', kb: 'sa' as KbDok },
          { id: 'pausch', op: '+', betrag: sa.pauschbetrag, norm: '§ 10c EStG', kb: 'sa' as KbDok },
        ].filter((p) => z(p.betrag) !== 0),
      },
      { id: 'agb', op: '−', betrag: r.aussergewoehnliche_belastungen, norm: '§ 33 Abs. 1, 3 EStG', kb: 'sa', teile: [{ id: 'krankheit', op: '+', betrag: r.krankheitskosten }, { id: 'zumutbar', op: '−', betrag: r.zumutbare_belastung }] },
      { id: 'einkommen', op: '=', betrag: r.einkommen, norm: '§ 2 Abs. 4 EStG', kb: 'ueberblick' },
      ...(r.guenstigerpruefung?.freibetraege_abgezogen ? [{ id: 'kfb', op: '−', betrag: r.guenstigerpruefung.freibetraege, norm: '§§ 31, 32 Abs. 6 EStG', kb: 'sa' as KbDok }] : []),
      { id: 'zve', op: '=', betrag: r.zu_versteuerndes_einkommen, norm: '§ 2 Abs. 5 EStG', kb: 'ueberblick' },
      { id: r.splitting ? 'tarif_splitting' : 'tarif', op: '', betrag: r.tarifliche_einkommensteuer, norm: '§ 32a EStG', kb: 'ueberblick' },
      ...(r.ermaessigung_35 ? [{ id: 'p35', op: '−', betrag: r.ermaessigung_35.ermaessigung, norm: '§ 35 Abs. 1 EStG', kb: 'sg' as KbDok, anlage: 'g', ...(e!.result.betriebe.some((b) => b.gewerbesteuer && !b.aus_bescheid) ? { vermerk: t('anl.gs.berechnet') } : {}) }] : []),
      ...(z(r.ermaessigung_35a) ? [{ id: 'p35a', op: '−', betrag: r.ermaessigung_35a, norm: '§ 35a Abs. 2, 3 EStG', kb: 'sa' as KbDok }] : []),
      ...(z(r.hinzurechnung_kindergeld) ? [{ id: 'kg', op: '+', betrag: r.hinzurechnung_kindergeld, norm: '§ 31 Satz 4 EStG', kb: 'sa' as KbDok }] : []),
      ...(z(r.kapital?.einkommensteuer) ? [{ id: 'p32d', op: '+', betrag: r.kapital!.einkommensteuer, norm: '§ 32d Abs. 1 EStG', kb: 'kap' as KbDok, anlage: 'kap' }] : []),
      { id: 'fest', op: '=', betrag: r.festzusetzende_einkommensteuer, norm: '§ 2 Abs. 6 EStG', kb: 'ueberblick' },
      { id: 'soli', op: '+', betrag: r.solidaritaetszuschlag, norm: '§ 3 Abs. 2, 3, § 4 SolZG', kb: 'ueberblick' },
      ...(z(r.kirchensteuer) ? [{ id: 'kirchensteuer', op: '+', betrag: r.kirchensteuer ?? 0, kb: 'ueberblick' as KbDok }] : []),
      { id: 'lst', op: '−', betrag: z(r.lohnsteuer) + z(r.solz_einbehalten) + z(r.kirchensteuer_einbehalten), norm: '§ 36 Abs. 2 Nr. 2 EStG', kb: 'n' },
      ...(r.kapital && z(r.kapital.anrechnung_kapitalertragsteuer) + z(r.kapital.anrechnung_solidaritaetszuschlag) + z(r.kapital.anrechnung_kirchensteuer) ? [{ id: 'kapest', op: '−', betrag: z(r.kapital.anrechnung_kapitalertragsteuer) + z(r.kapital.anrechnung_solidaritaetszuschlag) + z(r.kapital.anrechnung_kirchensteuer), norm: '§ 36 Abs. 2 Nr. 2 EStG', kb: 'kap' as KbDok, anlage: 'kap', ...(r.kapital_guenstigerpruefung ? { vermerk: t('es.ka.guenstiger', { tarif: eur(r.kapital_guenstigerpruefung.tariflich_gesamt), abg: eur(r.kapital_guenstigerpruefung.abgeltend_gesamt) }) + ' ' + t(r.kapital_guenstigerpruefung.tariflich ? 'es.ka.guenstiger.ja' : 'es.ka.guenstiger.nein') } : {}) }] : []),
      { id: z(r.erstattung) < 0 ? 'nachzahlung' : 'erstattung', op: '=', betrag: Math.abs(z(r.erstattung)), norm: '§ 36 Abs. 2, 4 EStG', kb: 'ueberblick' },
    ]
  }
  const baeume = $derived.by(() => {
    if (!e) return []
    if (e.selected === 'einzelveranlagung_ehegatten') return e.result.einzeln.map((r, i) => ({ name: vorname(e.persons[i]?.name ?? ''), pos: baum(r) }))
    const r = e.selected === 'zusammenveranlagung' ? e.result.zusammen : e.result.einzeln[0]
    return r ? [{ name: '', pos: baum(r) }] : []
  })
  // Each row with the field of the instance's sum over the separate assessments.
  const VGL: [string, (r: Rechnung) => number, 'zve' | 'to_be_assessed_einkommensteuer' | 'solidaritaetszuschlag' | 'refund'][] = [
    ['zve', (r) => z(r.zu_versteuerndes_einkommen), 'zve'],
    ['fest', (r) => z(r.festzusetzende_einkommensteuer), 'to_be_assessed_einkommensteuer'],
    ['soli', (r) => z(r.solidaritaetszuschlag), 'solidaritaetszuschlag'],
    ['erstattung', (r) => z(r.erstattung), 'refund'],
  ]
  /** the sentence around its amount, so the amount can stand large inside it */
  const satzTeile = $derived.by(() => {
    const m = e?.einfach.satz.match(/^(.*?)(\d[\d.]*,\d\d\s?€)(.*)$/s)
    return e?.einfach.amount != null && m ? { vor: m[1], betrag: m[2], nach: m[3] } : null
  })
  const belegName = (id: string) => e?.belege.find((b) => b.angabe_id === id)
</script>

{#snippet zeile(p: Pos)}
  <li class:sum={p.op === '='}>
    <details open={alle}>
      <summary><span class="op" aria-hidden="true">{p.op}</span><span class="was">{t(`es.z.${p.id}` as Key)}{#if p.name}<span class="quiet">, {p.name}</span>{/if}</span><span class="num">{eur(p.betrag)}</span></summary>
      <div class="innen">
        <p class="small">{p.norm ?? ''}{#if p.kb}{p.norm ? ' · ' : ''}<Quelle kb={KB[p.kb]} />{/if}</p>
        {#if p.vermerk}<p class="small quiet">{p.vermerk}</p>{/if}
        {#if p.anlage}<p class="small"><a href={'#/privat/est/anlagen/' + p.anlage}>{t('anl.oeffnen', { anlage: p.anlage.toUpperCase() })}</a></p>{/if}
        {#if p.belege?.length}
          <p class="small">{t('es.belege')}: {#each p.belege as b (b)}{@const x = belegName(b)}{#if x?.da}<a href={'#/belege/' + x.beleg_ids[0]}>{x.kind}</a>{:else if x}<span class="status attn">{t('eb.fehlt', { was: x.kind })}</span>{/if} {/each}</p>
        {/if}
        {#if p.teile?.length}<ul class="baum">{#each p.teile as x (x.id + (x.name ?? ''))}{@render zeile(x)}{/each}</ul>{/if}
      </div>
    </details>
  </li>
{/snippet}

<section class="page ergebnis">
  <EstTabs />
  <header class="page-head">
    <div>
      <h1>{t('pv.title')}</h1>
      {#if e}<p class="small quiet">{e.persons.map((p) => vorname(p.name)).join(' & ')} · {t(`es.art.${e.selected}` as Key)} · <span class="term" use:tip={e.frist.fall}>{e.frist.text}</span></p>{/if}
    </div>
    <div class="seg" role="group" aria-label={t('es.ansicht')}>
      <button type="button" aria-pressed={!detail} onclick={() => ansicht(false)}>{t('es.ansicht.einfach')}</button>
      <button type="button" aria-pressed={detail} onclick={() => ansicht(true)}>{t('es.ansicht.detail')}</button>
    </div>
  </header>
  <Refusal error={est.error} />

  {#if e && n}
    {#if !detail}
      {#if e.einfach.amount === null || e.einfach.amount === undefined}<EstZurueck {e} />
      {:else if satzTeile}<p class="hauptsatz" data-testid="satz">{satzTeile.vor}<strong class="hero">{satzTeile.betrag}</strong>{satzTeile.nach}</p>
      {:else}<p class="hauptsatz" data-testid="satz"><strong class="hero">{eur(String(e.einfach.amount).replace('-', ''))}</strong> {e.einfach.satz}</p>{/if}
      <p class="small quiet">{e.schaetzung}{e.result.not_computed.length ? ' · ' + t('es.unvollstaendig', { forms: e.result.not_computed.map((n) => n.form).join(', ') }) : ''}</p>
      <ul class="baum kurz">
        {#each e.einfach.rows as x (x.label)}
          <li><details><summary><span class="was">{x.label}</span><span class="num">{eur(x.amount)}</span></summary><dl class="teile">{#each x.teile as y (y.label)}<div><dt>{y.label}</dt><dd class="num">{eur(y.amount)}</dd></div>{/each}</dl></details></li>
        {/each}
      </ul>
      <Naechster text={n.text} action={n.action} href={n.href} attn={n.attn} />
      <EstHinweise {e} />
      {#if e.einfach.vergleich}
        <section class="block">
          <h2 class="label"><span>{t('es.vgl')}</span></h2>
          <p>{ohneNorm(e.einfach.vergleich)} <button type="button" class="link-btn" onclick={() => ansicht(true)}>{t('es.details')}</button></p>
        </section>
      {/if}
      <section class="block" data-testid="bescheid">
        <h2 class="label"><span>{t('eb2.titel')}</span></h2>
        <p>{t('eb2.link.text')} <a href="#/privat/est/bescheid">{t('eb2.link')}</a></p>
      </section>
    {:else}
      <Naechster text={n.text} action={n.action} href={n.href} attn={n.attn} />
      <p class="small quiet">{e.schaetzung}{e.result.not_computed.length ? ' · ' + t('es.unvollstaendig', { forms: e.result.not_computed.map((n) => n.form).join(', ') }) : ''}</p>
      {#each baeume as b, i (i)}
        <section class="block">
          <h2 class="label"><span>{b.name ? t('es.weg.person', { name: b.name }) : t('es.weg')}</span>{#if i === 0}<button type="button" class="link-btn" aria-pressed={alle} onclick={() => (alle = !alle)}>{t(alle ? 'es.zu' : 'es.auf')}</button>{/if}</h2>
          <ul class="baum" data-testid="schema">{#each b.pos as p (p.id)}{@render zeile(p)}{/each}</ul>
        </section>
      {/each}
      {#if zwei(e) && e.result.zusammen}
        <section class="block" id="vergleich">
          <h2 class="label"><span>{t('es.vgl')}</span></h2>
          <table class="tbl">
            <thead><tr><th scope="col"></th><th scope="col" class="num">{t('es.art.zusammenveranlagung')}</th>{#each e.result.einzeln as r, i (i)}<th scope="col" class="num">{vorname(e.persons[r.personen[0]]?.name ?? '')}</th>{/each}<th scope="col" class="num">{t('es.vgl.summe')}</th></tr></thead>
            <tbody>
              {#each VGL as [k, f, s] (k)}<tr><th scope="row">{t(`es.z.${k}` as Key)}</th><td class="num">{eur(f(e.result.zusammen))}</td>{#each e.result.einzeln as r, i (i)}<td class="num">{eur(f(r))}</td>{/each}<td class="num">{eur(z(e.result.individually_total?.[s]))}</td></tr>{/each}
            </tbody>
          </table>
          {#if e.einfach.vergleich}<p class="small">{e.einfach.vergleich}</p>{/if}
        </section>
      {/if}
      <EstHinweise {e} detail />
      <section class="block" id="punkte">
        <h2 class="label"><span>{t('es.punkte')}</span><span>{punkte.length}</span></h2>
        {#if punkte.length}<ul class="plain liste">{#each punkte as p (p.code + (p.person ?? ''))}<li data-punkt={p.code}><span>{p.text}</span>{#if p.sperrt}<span class="status attn">{t('es.punkt.sperrt')}</span>{/if}</li>{/each}</ul>
        {:else}<p class="small quiet">{t('es.punkte.keine')}</p>{/if}
      </section>
    {/if}
  {:else if !est.error}
    <p class="quiet" role="status">{t('au.laedt')}</p>
  {/if}
</section>

<style>
  .page-head {
    display: flex;
    flex-wrap: wrap;
    justify-content: space-between;
    gap: var(--s3);
    align-items: start;
  }
  .page-head h1,
  .page-head p {
    margin: 0;
  }
  .seg {
    display: inline-flex;
    border: var(--hairline);
    border-radius: 8px;
    overflow: hidden;
  }
  .seg button {
    border: 0;
    padding: var(--s2) var(--s3);
    background: none;
    font: inherit;
    cursor: pointer;
    min-height: 40px;
  }
  .seg button[aria-pressed='true'] {
    background: var(--accent);
    color: var(--on-accent, #fff);
  }
  .hauptsatz {
    margin: var(--s5) 0 var(--s2);
    font-size: var(--fs-xl);
    font-weight: var(--fw-semibold);
    line-height: 1.4;
  }
  .hero {
    font-size: var(--fs-hero);
    font-weight: var(--fw-bold);
    white-space: nowrap;
  }
  .baum {
    list-style: none;
    margin: 0;
    padding: 0;
  }
  .baum .baum {
    padding-left: var(--s4);
  }
  .baum summary {
    display: grid;
    grid-template-columns: 1.2em minmax(0, 1fr) auto;
    gap: var(--s2);
    padding: var(--s2) 0;
    border-bottom: var(--hairline);
    cursor: pointer;
    list-style: none;
  }
  .kurz summary {
    grid-template-columns: minmax(0, 1fr) auto;
  }
  .sum > details > summary {
    font-weight: var(--fw-semibold);
  }
  .innen {
    padding: var(--s1) 0 var(--s2) var(--s4);
  }
  .innen p {
    margin: var(--s1) 0;
  }
  .teile > div {
    display: flex;
    justify-content: space-between;
    gap: var(--s3);
    padding: var(--s1) 0 var(--s1) var(--s4);
  }
  .teile dd {
    margin: 0;
  }
  .block {
    margin-top: var(--s5);
  }
  .label {
    display: flex;
    justify-content: space-between;
    gap: var(--s3);
    font-size: var(--fs-md);
    margin: 0 0 var(--s2);
  }
  .tbl {
    width: 100%;
    border-collapse: collapse;
    font-size: var(--fs-sm);
  }
  .tbl th,
  .tbl td {
    padding: var(--s2) var(--s1);
    border-bottom: var(--hairline);
    text-align: left;
    font-weight: normal;
  }
  .tbl .num {
    text-align: right;
  }
  .plain {
    list-style: none;
    margin: 0;
    padding: 0;
  }
  .liste li {
    display: flex;
    flex-wrap: wrap;
    gap: var(--s2) var(--s4);
    justify-content: space-between;
    padding: var(--s2) 0;
    border-bottom: var(--hairline);
  }
</style>
