<script lang="ts">
  // Anlagen V, S, G and R: the overview with four rows, and each Anlage "Einfach" (what it adds in
  // one sentence and its few figures) or "Im Detail" (the lines of the form as the input sheet will
  // carry them, the checks, the open points and the sources). The values are the Meldung's. Below,
  // the entry of what each Anlage is computed from (PrivatAnlageEingabe).
  import { app } from '../lib/app.svelte'
  import { t } from '../lib/i18n.svelte'
  import { seg } from '../lib/router.svelte'
  import type { Key } from '../lib/strings'
  import { est, laden, eur, setze, feld, betrag, offen as frage, meldungenLesen, imDetail, setDetail, vorname, KB, type EstMeldung, type KbDok } from '../lib/est.svelte'
  import Refusal from '../lib/Refusal.svelte'
  import { tip } from '../lib/tip'
  import Quelle from '../lib/Quelle.svelte'
  import Crumbs from '../lib/Crumbs.svelte'
  import PrivatAnlageEingabe from './PrivatAnlageEingabe.svelte'

  let ms = $state<EstMeldung[]>([])
  laden().then((e) => e && meldungenLesen(e).then((x) => (ms = x), (x) => (est.error = x)))
  const e = $derived(est.e)
  const ANLAGEN = ['v', 's', 'g', 'r'] as const
  type A = (typeof ANLAGEN)[number]
  const KBA: Record<A, KbDok> = { v: 'v', s: 'sg', g: 'sg', r: 'r' }
  const anlage = $derived((ANLAGEN as readonly string[]).includes(seg()[3] ?? '') ? (seg()[3] as A) : null)
  let detail = $state(imDetail(app.profi))
  const ansicht = (on: boolean) => (setDetail(on), (detail = on))
  const werte = (a: A) => ms.flatMap((m) => m.werte).filter((w) => w.anlage === a.toUpperCase())
  const name = (i: number | null | undefined) => (i === null || i === undefined ? '' : vorname(e?.personen[i]?.name ?? ''))
  /** The one figure of an Anlage: the surplus, the profit or the taxable part of the Renten. */
  function summe(a: A): number | null {
    if (!e) return null
    const g = e.ergebnis
    if (a === 'v') return g.anlagen_v.length ? g.anlagen_v.reduce((s, x) => s + Number(x.ueberschuss), 0) : null
    if (a === 'r') return g.renten.some((r) => r.renten.length) ? g.renten.reduce((s, r) => s + Number(r.einkuenfte), 0) : null
    const b = g.betriebe.filter((x) => x.einkunftsart === (a === 's' ? 'selbstaendige_arbeit' : 'gewerbebetrieb'))
    return b.length ? b.reduce((s, x) => s + Number(x.gewinn), 0) : null
  }
  const zahl = (w: string) => (/^-?\d+(\.\d+)?$/.test(w) ? eur(w) : w)
  const offen = (a: A) => {
    const codes: Record<A, string[]> = { v: ['afa', 'verteilung', 'verbilligt', 'fahrten', 'miete'], r: ['rente', 'folgerente', 'steuerfreier'], s: ['einkunftsart'], g: ['einkunftsart', 'hoechstbetrag_35', 'gewerbe'] }
    return e?.offene_punkte.filter((p) => codes[a].some((c) => p.code.startsWith(c))) ?? []
  }
</script>

<section class="page">
  {#if anlage}<Crumbs trail={[[t('anl.titel'), '#/privat/est/anlagen']]} current={t(`anl.${anlage}` as Key)} />{/if}
  <header class="page-head">
    <h1>{anlage ? t(`anl.${anlage}` as Key) : t('anl.titel')}</h1>
    {#if anlage}
      <div class="seg" role="group" aria-label={t('es.ansicht')}>
        <button type="button" aria-pressed={!detail} onclick={() => ansicht(false)}>{t('es.ansicht.einfach')}</button>
        <button type="button" aria-pressed={detail} onclick={() => ansicht(true)}>{t('es.ansicht.detail')}</button>
      </div>
    {/if}
  </header>
  <Refusal error={est.error} />
  {#if e}
    {#if !anlage}
      <ul class="plain liste">
        {#each ANLAGEN as a (a)}
          {@const s = summe(a)}
          <li><span><strong>{t(`anl.${a}` as Key)}</strong><br /><span class="small quiet">{t(`anl.${a}.zeile` as Key)}</span></span><span class="num">{s === null ? t('anl.keine') : eur(s)}</span><a class="btn" href={'#/privat/est/anlagen/' + a}>{t(s === null ? 'anl.erfassen' : 'es.ansehen')}<span class="sr"> {t(`anl.${a}` as Key)}</span></a></li>
        {/each}
      </ul>
    {:else}
      {@const s = summe(anlage)}
      {#if s === null}
        <p>{t('anl.keine.lang')}</p>
      {:else if !detail}
        <p class="satz"><strong class="hero">{eur(s)}</strong><br />{t(`anl.${anlage}.satz` as Key, { betrag: eur(s) })}</p>
        <dl class="kurz">
          {#if anlage === 'v'}{#each e.ergebnis.anlagen_v as v (v.objekt)}{#each v.zurechnung as z, i (i)}{#if Number(z)}<div><dt>{t('anl.zurechnung', { name: name(i) })}</dt><dd class="num">{eur(z)}</dd></div>{/if}{/each}{/each}{/if}
          {#if anlage === 's' || anlage === 'g'}{#each e.ergebnis.betriebe.filter((b) => b.einkunftsart === (anlage === 's' ? 'selbstaendige_arbeit' : 'gewerbebetrieb')) as b (b.bezeichnung)}<div><dt>{b.bezeichnung}, {name(b.person)}</dt><dd class="num">{eur(b.gewinn)}</dd></div>{#if b.gewerbesteuer}<div data-testid="gewerbesteuer"><dt>{t('anl.gewerbesteuer')}{#if !b.aus_bescheid}<br /><span class="small quiet" use:tip={t('anl.gs.berechnet.tip')}>{t('anl.gs.berechnet')}</span>{/if}</dt><dd class="num">{eur(b.gewerbesteuer.gewerbesteuer)}</dd></div>{/if}{/each}{/if}
          {#if anlage === 'r'}{#each e.ergebnis.renten as r, i (i)}{#if r.renten.length}<div><dt>{t('anl.rente', { name: name(i) })}</dt><dd class="num">{eur(r.einkuenfte)}</dd></div>{/if}{/each}{/if}
        </dl>
        {#if offen(anlage).length}<p class="note attn">{t('anl.offen', { n: offen(anlage).length })} <button type="button" class="link-btn" onclick={() => ansicht(true)}>{t('es.details')}</button></p>{/if}
      {:else}
        <h2 class="label">{t('anl.zeilen')}</h2>
        <ul class="plain liste" data-testid="zeilen">
          {#each werte(anlage) as w (w.schluessel)}<li><span>{#if w.zeile}<span class="mono quiet">{t('anl.zeile', { n: w.zeile })}</span> {/if}{w.bezeichnung}{#if w.person !== null && w.person !== undefined}<span class="quiet">, {name(w.person)}</span>{/if}</span><span class="num">{zahl(w.wert)}</span></li>{/each}
        </ul>
        {#if anlage === 'v'}
          {#each e.ergebnis.anlagen_v as v (v.objekt)}
            <h2 class="label">{t('anl.pruefungen')}</h2>
            <p class="small">{t(v.anschaffungsnah.ueberschritten ? 'anl.v.15.ueber' : 'anl.v.15', { summe: eur(v.anschaffungsnah.summe_im_zeitraum), grenze: eur(v.anschaffungsnah.grenze) })}</p>
          {/each}
        {/if}
        <h2 class="label">{t('es.punkte')}</h2>
        {#if offen(anlage).length}<ul class="plain liste">{#each offen(anlage) as p (p.code)}<li><span>{p.text}</span>{#if p.sperrt}<span class="status attn">{t('es.punkt.sperrt')}</span>{/if}</li>{/each}</ul>{:else}<p class="small quiet">{t('es.punkte.keine')}</p>{/if}
      {/if}
      {#if anlage === 'v' && frage(e, 'fahrten_rhythmus')}
        {#each e.angaben.filter((a) => a.art === 'mietobjekt_jahr' && (a.werte as { fahrten?: unknown }).fahrten) as a (a.id)}
          {@const f = (a.werte as { fahrten: Record<string, unknown> }).fahrten}
          <fieldset class="frage" data-frage="fahrten_rhythmus"><legend><span class="status attn">{t('es.frage')}</span> {e.offene_punkte.find((x) => x.code === 'fahrten_rhythmus')?.text}</legend>
            <label class="check"><input type="radio" name={'rh-' + a.id} checked={f.regelmaessig === true} onchange={() => setze('mietobjekt_jahr', a.bezug ?? null, { fahrten: { ...f, regelmaessig: true } })} /> {t('es.ja')}</label>
            <label class="check"><input type="radio" name={'rh-' + a.id} checked={f.regelmaessig === false} onchange={() => setze('mietobjekt_jahr', a.bezug ?? null, { fahrten: { ...f, regelmaessig: false } })} /> {t('es.nein')}</label>
          </fieldset>
        {/each}
      {/if}
      {#if anlage === 'g' && (frage(e, 'gewerbesteuer_hinzurechnungen') || frage(e, 'gewerbeertrag_fehlt'))}
        {#each e.angaben.filter((a) => a.art === 'gewinn') as a (a.id)}
          <fieldset class="frage" data-frage="gewerbesteuer_hinzurechnungen"><legend><span class="status attn">{t('es.frage')}</span> {t('anl.g.hinzu')}</legend>
            <label class="check"><input type="radio" name={'hz-' + a.id} checked={feld(a, 'hinzurechnungen') === 'true'} onchange={() => setze('gewinn', a.bezug ?? null, { hinzurechnungen: true })} /> {t('es.ja')}</label>
            <label class="check"><input type="radio" name={'hz-' + a.id} checked={feld(a, 'hinzurechnungen') === 'false'} onchange={() => setze('gewinn', a.bezug ?? null, { hinzurechnungen: false })} /> {t('es.nein')}</label>
          </fieldset>
          {#if feld(a, 'hinzurechnungen') === 'true'}
            <label class="field" for={'ge-' + a.id}><span>{t('anl.g.ertrag')}</span><input id={'ge-' + a.id} inputmode="decimal" value={feld(a, 'gewerbeertrag')} onchange={(ev) => setze('gewinn', a.bezug ?? null, { gewerbeertrag: betrag(ev.currentTarget.value) })} /></label>
          {/if}
        {/each}
      {/if}
      <PrivatAnlageEingabe {anlage} />
      <p class="small">{t('es.quelle')}: <Quelle kb={KB[KBA[anlage]]} label={false} /></p>
    {/if}
  {/if}
</section>

<style>
  .page-head {
    display: flex;
    flex-wrap: wrap;
    justify-content: space-between;
    gap: var(--s3);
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
  .hero {
    font-size: var(--fs-xl, 1.75rem);
  }
  .plain {
    list-style: none;
    margin: 0;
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
  .kurz > div {
    display: flex;
    justify-content: space-between;
    gap: var(--s3);
    padding: var(--s2) 0;
    border-bottom: var(--hairline);
  }
  .kurz dd {
    margin: 0;
  }
  .frage {
    display: flex;
    flex-wrap: wrap;
    gap: var(--s2) var(--s4);
    border: 0;
    padding: 0;
    margin: var(--s4) 0 0;
  }
  .label {
    font-size: var(--fs-md);
    margin: var(--s5) 0 var(--s2);
  }
</style>
