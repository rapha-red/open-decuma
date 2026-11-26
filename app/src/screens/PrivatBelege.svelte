<script lang="ts">
  // Belege of a household: the drop zone first, then what the Erklärung expects by kind with
  // "n von m da", each with the Angabe it supports. An upload is filed and linked to that Angabe;
  // the values are typed in the interview. Where the installation's reading port read a Beleg, its
  // values show as "gelesen" or "bitte prüfen" and become the Angabe only by "Übernehmen"; where its
  // Hinweis provider derived Hinweise from it, they wait here. Without either nothing mentions a
  // reading. Belege are kept and handed in only on request.
  import { command, hochladen } from '../lib/api'
  import { t } from '../lib/i18n.svelte'
  import { seg } from '../lib/router.svelte'
  import { tip } from '../lib/tip'
  import type { Key } from '../lib/strings'
  import { ARTEN as TYPEN } from '../lib/belege.svelte'
  import { est, laden, setze, tun, eur, vorname, pfad, JAHR, type Erklaerung } from '../lib/est.svelte'
  import Icon from '../lib/Icon.svelte'
  import Refusal from '../lib/Refusal.svelte'
  import Sheet from '../lib/Sheet.svelte'

  laden()
  const e = $derived(est.e)
  type B = Erklaerung['belege'][number]
  const ARTEN = ['lohnsteuerbescheinigung', 'versicherungsbescheinigung', 'spendenquittung', 'handwerkerrechnung', 'mietunterlage', 'rentenbescheinigung', 'betriebsunterlage', 'sonstiges'] as const
  const gruppen = $derived(ARTEN.map((a) => [a, e?.belege.filter((b) => b.belegart === a) ?? []] as const).filter(([, l]) => l.length))
  const fehlt = $derived(e?.belege.filter((b) => !b.da) ?? [])
  const angabe = (b: B) => e?.angaben.find((a) => a.id === b.angabe_id)
  /** The interview step of an Angabe, and for whom it is. */
  const SCHRITT: Record<string, string> = { lohnsteuerbescheinigung: 'arbeit', aufwand: 'haushalt', mietobjekt_jahr: '', rente_jahr: '', gewinn: '' }
  function schritt(b: B): string {
    const a = angabe(b)
    if (!a) return '#/privat/est'
    const art = (a.werte as { art?: string }).art
    if (a.kind === 'aufwand') return pfad(art === 'spende' ? 'spenden' : art === 'kinderbetreuung' ? 'kinder' : art === 'krankheitskosten' ? 'agb' : art === 'sonstige_vorsorge' ? 'vorsorge' : 'haushalt')
    return SCHRITT[a.kind] ? pfad(SCHRITT[a.kind]) : '#/privat/est/anlagen'
  }
  const wer = (b: B) => {
    const p = e?.persons.find((x) => x.id === angabe(b)?.bezug)
    return p ? vorname(p.name) : ''
  }
  const wert = (b: B) => {
    const w = angabe(b)?.werte as Record<string, string> | undefined
    return w?.amount ?? w?.bruttoarbeitslohn ?? w?.gewinn ?? w?.jahresbetrag ?? null
  }

  let ziel = $state('')
  $effect(() => {
    if (!fehlt.some((b) => b.angabe_id === ziel)) ziel = fehlt[0]?.angabe_id ?? ''
  })
  let busy = $state(false)
  async function ablegen(files: FileList | null, b?: B) {
    const z = b ?? fehlt.find((x) => x.angabe_id === ziel) ?? fehlt[0]
    if (!files?.length) return
    busy = true
    est.error = null
    try {
      const seiten = []
      for (const f of files) seiten.push((await hochladen(f)).hash)
      const r = await command('beleg.deliver', { pages: seiten, channel: 'app' }, { idempotencyKey: crypto.randomUUID() })
      const a = z && angabe(z)
      if (a) await setze(a.kind, a.bezug ?? null, {}, a.kind === 'aufwand' ? (a.werte as { art: string }).art : undefined, r.beleg_id)
      else await laden()
      if (est.e?.hinweis_lesung) await tun(() => command('notice.create_from_beleg', { year: JAHR, beleg_id: r.beleg_id }))
    } catch (x) {
      est.error = x
    } finally {
      busy = false
    }
  }
  const offen = $derived(seg()[1] && !['alle', 'ohne-buchung'].includes(seg()[1]) ? seg()[1] : null)
  const gezeigt = $derived(offen ? e?.belege.find((b) => b.beleg_ids.includes(offen)) : undefined)
  /** The Hinweise a provider derived from this Beleg, while open. */
  const wartend = $derived(offen ? (e?.notices.filter((h) => h.beleg_id === offen && h.state === 'offen') ?? []) : [])
  const neu = (b: B) => b.read.some((g) => !g.uebernommen)
  /** "Übernehmen": the read values become the Angabe, with the origin beleg. */
  function uebernehmen(b: B) {
    const a = angabe(b)
    if (!a) return
    const werte = { ...(a.werte as object), ...Object.fromEntries(b.read.map((g) => [g.feld === 'betrag' ? 'amount' : g.feld, String(g.wert)])) }
    tun(() => command('input.set', { year: JAHR, id: a.id, kind: a.kind, ...(a.bezug ? { bezug: a.bezug } : {}), werte, origin: 'beleg', beleg_ids: a.beleg_ids }))
  }
  const label = (g: B['read'][number]) => (g.number ? t(`es.f.lsb.nr${g.number.split(',')[0]}` as Key) + (g.number.includes(',') ? ` (Nr. ${g.number})` : '') : t('eb.g.betrag'))
</script>

<section class="page">
  <header class="page-head">
    <h1>{t('eb.title')}</h1>
    {#if e}<span class="small">{t('eb.stand', { n: e.belege.length - fehlt.length, m: e.belege.length })}</span>{/if}
  </header>
  <p class="quiet lead">{t('eb.line')}</p>
  <Refusal error={est.error} />

  <div class="ablage">
    <Icon name="hochladen" size={24} />
    <p><strong>{t('eb.drop')}</strong><br /><span class="small">{t('eb.drop.line')}</span></p>
    {#if fehlt.length}
      <label class="field" for="eb-ziel"><span>{t('eb.gehoert')}</span>
        <select id="eb-ziel" bind:value={ziel}>{#each fehlt as b (b.angabe_id)}<option value={b.angabe_id}>{b.kind}{wer(b) ? ', ' + wer(b) : ''}</option>{/each}</select>
      </label>
    {/if}
    <span class="knoepfe">
      <label class="btn primary">{t('eb.hoch')}<input class="sr" type="file" accept={TYPEN} multiple disabled={busy} data-testid="eb-datei" onchange={(ev) => ablegen(ev.currentTarget.files)} /></label>
      <label class="btn"><Icon name="kamera" size={16} />{t('eb.foto')}<input class="sr" type="file" accept="image/*" capture="environment" disabled={busy} onchange={(ev) => ablegen(ev.currentTarget.files)} /></label>
    </span>
  </div>

  {#if !e && !est.error}<p class="quiet" role="status">{t('au.laedt')}</p>{/if}
  {#if e}
    {#each gruppen as [art, list] (art)}
      <section class="block" data-art={art}>
        <h2 class="label"><span class="term" use:tip={t(`eb.art.${art}.tip` as Key)}>{t(`eb.art.${art}` as Key)}</span><span>{t('eb.stand', { n: list.filter((b) => b.da).length, m: list.length })}</span></h2>
        <ul class="plain docs">
          {#each list as b (b.angabe_id)}
            <li>
              <span>{#if b.da}<a href={'#/belege/' + b.beleg_ids[0]}><strong>{b.kind}</strong></a>{:else}<strong>{b.kind}</strong>{/if}{#if wer(b)}<span class="quiet">, {wer(b)}</span>{/if}<br /><a class="small" href={schritt(b)}>{t('eb.zum.schritt')}</a></span>
              <span class="num">{wert(b) ? eur(wert(b)) : ''}</span>
              <span class="status {b.da ? 'an' : 'attn'}">{t(!b.da ? 'eb.s.fehlt' : neu(b) ? 'eb.s.gelesen' : b.read.length ? 'eb.s.uebernommen' : 'eb.s.abgelegt')}</span>
              <span class="do">{#if !b.da}<label class="btn"><Icon name="hochladen" size={16} />{t('eb.hoch')}<span class="sr"> {b.kind}</span><input class="sr" type="file" accept={TYPEN} disabled={busy} onchange={(ev) => ablegen(ev.currentTarget.files, b)} /></label>{:else}<a class="btn" href={'#/belege/' + b.beleg_ids[0]}>{t('es.ansehen')}</a>{/if}</span>
            </li>
          {/each}
        </ul>
      </section>
    {/each}
    {#if !e.belege.length}<p class="quiet">{t('eb.leer')}</p>{/if}
    <p class="small foot">{e.belege_hinweis} <a href="#/belege/alle">{t('eb.archiv')}</a></p>
  {/if}
</section>

{#if offen}
  <Sheet title={gezeigt?.kind ?? t('eb.title')} close="#/belege" trail={[[t('eb.title'), '#/belege']]}>
    {#if gezeigt}
      {#if gezeigt.read.length}
        <p class="status an">{t(neu(gezeigt) ? 'eb.s.gelesen' : 'eb.s.uebernommen')}</p>
        <h3 class="label">{t('eb.werte')}</h3>
        <dl class="facts" data-testid="gelesen">
          {#each gezeigt.read as g (g.feld)}
            <div class="fact"><dt>{label(g)} <span class="status {g.state === 'gelesen' ? '' : 'attn'}">{t(g.state === 'gelesen' ? 'eb.g.gelesen' : 'eb.g.pruefen')}</span></dt><dd class="num">{eur(g.wert)}</dd></div>
          {/each}
        </dl>
        {#if neu(gezeigt)}<p><button type="button" class="btn primary" onclick={() => uebernehmen(gezeigt)}>{t('es.h.ja')}</button> <span class="small quiet">{t('eb.g.line')}</span></p>{/if}
      {:else}
        <p class="status an">{t('eb.s.abgelegt')}</p>
        <p class="note">{t('eb.os')}</p>
      {/if}
      {#each wartend as h (h.id)}
        <p class="note"><strong>{h.title}</strong> · {Number(h.wirkung) > 0 ? '+' : ''}{eur(h.wirkung)}<br /><button type="button" class="btn" onclick={() => tun(() => command('notice.adopt', { id: h.id! }))}>{t('es.h.ja')}</button> <button type="button" class="btn" onclick={() => tun(() => command('notice.dismiss', { year: JAHR, id: h.id! }))}>{t('es.h.nein')}</button></p>
      {/each}
      <dl class="facts">
        <div class="fact"><dt>{t('eb.art')}</dt><dd>{t(`eb.art.${gezeigt.belegart}` as Key)}</dd></div>
        {#if wer(gezeigt)}<div class="fact"><dt>{t('eb.person')}</dt><dd>{wer(gezeigt)}</dd></div>{/if}
        {#if wert(gezeigt)}<div class="fact"><dt>{t('eb.wert')}</dt><dd>{eur(wert(gezeigt))}</dd></div>{/if}
        {#if gezeigt.belegart === 'handwerkerrechnung' || angabe(gezeigt)?.werte?.['art' as never] === 'kinderbetreuung'}
          <div class="fact"><dt><span class="term" use:tip={t('eb.zahlung.tip')}>{t('eb.zahlung')}</span></dt><dd>{t((angabe(gezeigt)?.werte as { ueberweisung?: boolean }).ueberweisung === false ? 'eb.zahlung.bar' : 'eb.zahlung.ueberweisung')}</dd></div>
        {/if}
        <div class="fact"><dt>{t('eb.schritt')}</dt><dd><a href={schritt(gezeigt)}>{t('eb.zum.schritt')}</a></dd></div>
      </dl>
      <p><a href={'#/belege/alle/' + offen}>{t('eb.original')}</a></p>
      <p class="small">{e?.belege_hinweis}</p>
    {:else}
      <p>{t('eb.nicht_zugeordnet')} <a href={'#/belege/alle/' + offen}>{t('eb.original')}</a></p>
    {/if}
  </Sheet>
{/if}

<style>
  .lead {
    max-width: 70ch;
  }
  .ablage {
    display: grid;
    justify-items: center;
    gap: var(--s3);
    text-align: center;
    padding: var(--s6) var(--s4);
    border: 1px dashed var(--line-strong, var(--line));
    border-radius: 8px;
  }
  .knoepfe {
    display: flex;
    flex-wrap: wrap;
    justify-content: center;
    gap: var(--s2) var(--s3);
  }
  .knoepfe .btn {
    min-height: 48px;
    padding-inline: var(--s5);
  }
  .ablage .field {
    width: min(100%, 360px);
    text-align: left;
  }
  .ablage select {
    width: 100%;
    max-width: 100%;
  }
  .ablage p {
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
  .plain {
    list-style: none;
    margin: 0;
    padding: 0;
  }
  .docs li {
    display: grid;
    grid-template-columns: minmax(0, 1fr) 110px 110px auto;
    gap: var(--s2) var(--s4);
    align-items: center;
    padding: var(--s2) 0;
    border-bottom: var(--hairline);
  }
  .foot {
    margin-top: var(--s5);
  }
  @media (max-width: 760px) {
    .docs li {
      grid-template-columns: minmax(0, 1fr) auto;
    }
    .docs .num:empty {
      display: none;
    }
  }
</style>
