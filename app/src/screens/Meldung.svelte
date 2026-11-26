<script lang="ts">
  import Glosse from '../lib/Glosse.svelte'
  // One Meldung: the Rückfrage about the Organkreis first, then "Nächster Schritt", then every
  // Kennzahl as a row (plain label first, Kennzahl second, Bemessungsgrundlage and tax). A row opens
  // its Buchungen; a Buchung opens over the Meldung and leads on to Beleg and Konto. The one large
  // number closes the table. Transmitted versions and differences stay readable below.
  import { app, berater } from '../lib/app.svelte'
  import { command } from '../lib/api'
  import { go } from '../lib/router.svelte'
  import { toast } from '../lib/toast.svelte'
  import Sheet from '../lib/Sheet.svelte'
  import Pruefvermerk from '../lib/Pruefvermerk.svelte'
  import { t, datum } from '../lib/i18n.svelte'
  import { route, href, seg } from '../lib/router.svelte'
  import { tip } from '../lib/tip'
  import { cent, geld } from '../lib/buch'
  import type { Key } from '../lib/strings'
  import { freigabeFremd, meldungLesen, rundung, zustandText, zustandKlasse, aktion, labelVon, type Meldung, type Kennzahlwert, type Beitrag } from '../lib/steuern'
  import Naechster from '../lib/Naechster.svelte'
  import Refusal from '../lib/Refusal.svelte'
  import Organkreis from '../lib/Organkreis.svelte'
  import FristZeile from '../lib/FristZeile.svelte'
  import Vergleich from '../lib/Vergleich.svelte'
  import Buchung from './Buchung.svelte'
  import Crumbs from '../lib/Crumbs.svelte'

  let { id }: { id: string } = $props()
  const s = $derived(seg())
  let m = $state<Meldung | null>(null)
  let error = $state<unknown>(null)
  const laden = () => meldungLesen(id).then((x) => ((m = x), (error = null)), (e) => (error = e))
  laden()

  /** One row per line of the form: its Bemessungsgrundlage and its tax side by side. */
  type Zeile = { zeile: number; lead: Kennzahlwert; base?: Kennzahlwert; tax?: Kennzahlwert }
  const zeilen = $derived.by((): Zeile[] => {
    if (!m) return []
    const by = new Map<number, Zeile>()
    for (const k of m.kennzahlen) {
      if (k.kennzahl === '83') continue
      const z = by.get(k.zeile) ?? { zeile: k.zeile, lead: k }
      if (k.art === 'bemessungsgrundlage') ((z.base = k), (z.lead = k))
      else z.tax = k
      by.set(k.zeile, z)
    }
    return [...by.values()]
  })
  const hatWert = (z: Zeile) => z.lead.art !== 'summe' && [z.base, z.tax].some((k) => k && (Number(k.gemeldet) !== 0 || k.buchungen.length))
  const alle = $derived(route.query.alle === '1')
  const sichtbar = $derived(alle ? zeilen : zeilen.filter(hatWert))
  /** Output tax from sales first, then input tax from expenses, then what the form adds. */
  const GRUPPEN = ['ust', 'vst', 'rest'] as const
  const gruppe = (z: Zeile) => (z.lead.art === 'vorsteuer' ? 'vst' : z.lead.art === 'summe' || z.lead.art === 'angabe' ? 'rest' : 'ust')
  const offen = $derived(route.query.kz)
  const auf = (z: Zeile) => href(`/steuern/${id}`, { ...route.query, kz: offen === z.lead.schluessel ? undefined : z.lead.schluessel })
  const wert = (k: Kennzahlwert | undefined) => (!k ? '' : k.art === 'angabe' && k.einheit !== 'cent' ? k.gemeldet : geld(k.gemeldet))
  /** The Buchungen behind a row, one line each, with what they add to the base and to the tax. */
  function beitraege(z: Zeile) {
    const by = new Map<string, { b: Beitrag; base: number; tax: number }>()
    for (const [k, seite] of [[z.base, 'base'], [z.tax, 'tax']] as const)
      for (const b of k?.buchungen ?? []) {
        const x = by.get(b.buchung_id) ?? { b, base: 0, tax: 0 }
        x[seite] += cent(String(b.betrag)) ?? 0
        by.set(b.buchung_id, x)
      }
    return [...by.values()]
  }
  const tipVon = (k: Kennzahlwert) => `${k.bezeichnung}. ${t('meldung.quelle')}: ${k.quelle.text}${k.hinweis ? '. ' + k.hinweis : ''}`
  const schritt = $derived(m?.naechster_schritt)
  const ziel = (h: string | null | undefined) => (h ? (h.startsWith('#') ? h : '#' + h) : undefined)
  const letzte = $derived(m?.versionen.at(-1))
  const zurueckZu = $derived(href(`/steuern/${id}`, { kz: route.query.kz }))

  // Prüfvermerk of a Berater: scope and comment, bound to the hash of this Meldungsstand (D-282).
  let umfang = $state<'ganz' | 'umsatz' | 'vorsteuer'>('ganz')
  let kommentar = $state('')
  let pvFehler = $state<unknown>(null)
  let pvNeu = $state(0)
  async function festhalten(e: SubmitEvent) {
    e.preventDefault()
    pvFehler = null
    try {
      await command('pruefvermerk.festhalten', { meldung: id, hash: m!.stand_hash, umfang, kommentar: kommentar.trim() || undefined })
      toast(t('pv.gespeichert'))
      kommentar = ''
      pvNeu++
      go(`/steuern/${id}`)
    } catch (err) {
      pvFehler = err
    }
  }
</script>

<section class="page meldung">
  <Refusal {error} />
  {#if m}
    <Crumbs trail={[[t('nav.steuern'), '#/steuern/fristen'], [t('steuern.meldungen'), '#/steuern/meldungen']]} current={m.bezeichnung} />
    <div class="page-head">
      <div>
        <h1>{m.bezeichnung}</h1>
        <p class="quiet">
          {app.mandant?.anzeigename} · {t('meldung.meta', { von: datum(m.zeitraum.von), bis: datum(m.zeitraum.bis) })}
          · <span class="status {zustandKlasse(m.zustand, schritt?.code)}" data-testid="zustand"><span use:tip={m.zustand === 'freigegeben' ? t('zustand.freigegeben.tip') : m.zustand === 'entfaellt' ? t('zustand.entfaellt.tip') : undefined}>{zustandText(m.zustand, schritt?.code)}</span></span>
          {#if m.berichtigte_anmeldung}{' · '}<Glosse text={t('meldung.berichtigt')} />{/if}
        </p>
        {#if m.frist}<FristZeile frist={m.frist} zahllast={Number(m.ergebnis.gemeldet) > 0} />{/if}
      </div>
    </div>

    <Organkreis {m} neu={laden} />
    {#if schritt && schritt.code !== 'keiner' && m.organkreis !== 'offen' && !freigabeFremd(schritt)}
      <Naechster text={schritt.text} action={aktion(schritt) || undefined} href={ziel(schritt.href)} attn={['vorgaenge_klaeren', 'pruefung_fehlgeschlagen', 'steuernummer_fehlt', 'uebermitteln', 'berichtigen'].includes(schritt.code)} />
    {/if}
    {#if m.freigabe?.zustand === 'verfallen'}<p class="note attn">{t('fr.veraltet')}</p>{/if}
    {#each m.hinweise as h (h.code)}<p class="note" data-hinweis={h.code}>{h.text}</p>{/each}

    {#if letzte}
      <p class="note" class:attn={m.zustand === 'berichtigung_noetig'}>
        {t(letzte.weg === 'extern' ? 'meldung.extern' : 'meldung.sent', { datum: datum(letzte.uebermittelt_am) })} <span class="mono">{letzte.transferticket}</span>
      </p>
    {/if}
    {#if m.abweichungen.length}<Vergleich {m} />{/if}

    <div class="table kennzahlen">
      <table aria-label={m.bezeichnung}>
        <thead>
          <tr>
            <th scope="col"><span class="sr">{t('meldungen.meldung')}</span></th>
            <th scope="col" class="num"><span class="term" use:tip={t('meldung.col.base.tip')}>{t('meldung.col.base')}</span></th>
            <th scope="col" class="num"><span class="term" use:tip={t('meldung.col.tax.tip')}>{t('meldung.col.tax')}</span></th>
          </tr>
        </thead>
        {#each GRUPPEN as g (g)}
        {#if sichtbar.some((z) => gruppe(z) === g)}
        <tbody>
          <tr class="gruppe"><th scope="rowgroup" colspan="3"><span use:tip={t(`meldung.g.${g}.tip` as Key)}>{t(`meldung.g.${g}` as Key)}</span></th></tr>
          {#each sichtbar.filter((z) => gruppe(z) === g) as z (z.zeile)}
            {@const n = beitraege(z).length}
            <tr class:summe={z.lead.art === 'summe'}>
              <td class="first">
                <span class="lbl">
                  <strong use:tip={tipVon(z.lead)}>{labelVon(z.lead)}</strong>
                  <span class="mono quiet"><span use:tip={t('meldung.kz.tip')}>{[z.base?.kennzahl, z.tax?.kennzahl].filter(Boolean).map((k) => 'Kz ' + k).join(' / ') || t('meldung.zeile', { n: z.zeile })}</span></span>
                  {#if n}<a class="link-btn mehr" href={auf(z)} aria-expanded={offen === z.lead.schluessel}>{n === 1 ? t('meldung.buchung') : t('meldung.buchungen', { n })}</a>{/if}
                </span>
              </td>
              <td class="num" data-label={t('meldung.col.base')}>{wert(z.base)}</td>
              <td class="num" data-label={t('meldung.col.tax')}>{wert(z.tax)}</td>
            </tr>
            {#if offen === z.lead.schluessel}
              {#each [z.base, z.tax].filter((k) => k && k.betriebe.length > 1) as k}
                {#each k!.betriebe as b}<tr class="unter"><td colspan="3" class="quiet">{t('meldung.betrieb', { betrieb: b.bezeichnung, betrag: geld(b.exakt) })}</td></tr>{/each}
              {/each}
              {#each beitraege(z) as { b, base, tax } (b.buchung_id)}
                <tr class="unter">
                  <td class="first"><a href={href(`/steuern/${id}/buchung/${b.buchung_id}`, { kz: z.lead.schluessel })}><span class="quiet datum">{datum(b.datum)}</span> {b.text}</a></td>
                  <td class="num" data-label={t('meldung.col.base')}>{z.base ? geld(base) : ''}</td>
                  <td class="num" data-label={t('meldung.col.tax')}>{z.tax ? geld(tax) : ''}</td>
                </tr>
              {/each}
            {/if}
          {/each}
        </tbody>
        {/if}
        {/each}
        <tfoot>
          <tr class="ergebnis">
            <td colspan="2">
              <strong class="h-ergebnis"><span class="term" use:tip={t('meldung.ergebnis.tip')}>{t(Number(m.ergebnis.gemeldet) < 0 ? 'meldung.erstattung' : 'meldung.zahllast')}</span></strong>
              <span class="mono quiet">Kz 83</span>
              {#if m.frist && m.zustand !== 'entfaellt' && Number(m.ergebnis.gemeldet) > 0}<span class="quiet"> · <a href="#/steuern/verwaltung/zahlungen?f.zustand=alle" data-testid="zahlung-link">{t('frist.zahlbar', { datum: datum(m.frist.zahlung_bis) })}</a></span>{/if}
            </td>
            <td class="num"><span class="hero" data-testid="ergebnis">{geld(String(m.ergebnis.gemeldet).replace('-', ''))}</span></td>
          </tr>
        </tfoot>
      </table>
    </div>
    <p class="actions left"><a class="link-btn" href={href(`/steuern/${id}`, { ...route.query, alle: alle ? undefined : '1' })}>{t(alle ? 'meldung.nur_werte' : 'meldung.alle_zeilen')}</a></p>

    {#if m.offene_vorgaenge.length && m.zustand !== 'entfaellt'}
      <section class="note attn offen">
        <p><strong><span class="term" use:tip={t('meldung.offen.tip')}>{t('meldung.offen', { n: m.offene_vorgaenge.length })}</span></strong></p>
        <ul class="plain">
          {#each m.offene_vorgaenge as v (v.vorgang_id)}
            <li>
              <a href={`#/eingang/${v.vorgang_id}`}>{v.belegdatum ? t('meldung.offen.vorgang', { datum: datum(v.belegdatum) }) : t('meldung.offen.ohne_datum')}</a>
              {#if v.wirkung}<span class="quiet">{t('meldung.offen.wirkung', { betrag: geld(v.wirkung.zahllast) })}</span>{/if}
              <a class="link-btn" href={`#/eingang/${v.vorgang_id}`}>{t('fr.offen.klaeren')}</a>
            </li>
          {/each}
        </ul>
      </section>
    {/if}

    <details class="regeln">
      <summary><span class="term" use:tip={t('meldung.regeln.tip')}>{t('meldung.regeln')}</span></summary>
      <ul class="plain">
        {#each m.regeln as r}
          <li><span>{t(`meldung.regel.${r.art}` as Key)} {r.kennung}, {datum(r.gueltig_ab)}</span><a class="quiet" href={r.quelle_url} rel="noreferrer noopener" target="_blank">{t('meldung.quelle')}</a></li>
        {/each}
        {#each m.formular.rundung as r}
          <li><span use:tip={r.quelle.text}>{rundung(r)}</span><a class="quiet" href={r.quelle.url} rel="noreferrer noopener" target="_blank">{t('meldung.quelle')}</a></li>
        {/each}
      </ul>
    </details>

    {#if m.versionen.length}
      <section>
        <h2 class="list-head">{t('meldung.versionen')}</h2>
        <ul class="plain versionen">
          {#each m.versionen as v (v.version)}
            <li>{t('meldung.versionen.v', { n: v.version, weg: t(`meldung.weg.${v.weg}` as Key), datum: datum(v.uebermittelt_am), ticket: v.transferticket })} · {t(v.zustand === 'berichtigt' ? 'zustand.berichtigt' : 'zustand.uebermittelt')}</li>
          {/each}
        </ul>
      </section>
    {/if}

    {#key pvNeu}<Pruefvermerk meldung={id} />{/key}
    {#if berater() && m.zustand !== 'entfaellt'}
      <!-- A Berater never gives the Freigabe (D-117): the one action here is the Prüfvermerk. -->
      <div class="actions left cta">
        <a class="btn primary" href={`#/steuern/${id}/pruefvermerk`}>{t('pv.festhalten')}</a>
        <span class="quiet" use:tip={t('recht.berater.keine_freigabe')}>{t('pv.nur_mandant')}</span>
      </div>
    {:else if m.zustand !== 'entfaellt'}
      <div class="actions left cta">
        {#if m.zustand === 'freigegeben'}
          <a class="btn primary" href={`#/steuern/${id}/freigabe`}>{t('meldung.cta.ticket')}</a>
        {:else if m.zustand === 'uebermittelt'}
          <a class="btn" href={`#/steuern/${id}/freigabe`}>{t('meldung.cta.protokoll')}</a>
        {:else if m.organkreis !== 'offen'}
          <a class="btn primary" href={`#/steuern/${id}/freigabe`}>{t(m.zustand === 'berichtigung_noetig' ? 'meldung.cta.again' : 'meldung.cta')}</a>
        {/if}
      </div>
      {#if !m.versionen.length && m.zustand !== 'freigegeben'}
        <p class="quiet woanders"><a href={`#/steuern/meldungen/extern?meldung=${id}`}>{t('meldung.woanders')}</a> {t('meldung.woanders.zeile')}</p>
      {/if}
    {/if}
  {/if}
</section>

{#if s[2] === 'pruefvermerk' && m && berater()}
  <Sheet title={t('pv.festhalten')} sub={`${m.bezeichnung} · ${t('fr.hash', { hash: m.stand_hash.slice(0, 12) })}`} close={`#/steuern/${id}`} trail={[[m.bezeichnung, `#/steuern/${id}`]]}>
    <form id="pv-form" onsubmit={festhalten}>
      <div class="field"><label for="pv-umfang"><span use:tip={t('pv.umfang.tip')}>{t('pv.umfang')}</span></label>
        <select id="pv-umfang" bind:value={umfang}>{#each ['ganz', 'umsatz', 'vorsteuer'] as const as u (u)}<option value={u}>{t(`pv.umfang.${u}`)}</option>{/each}</select>
      </div>
      <div class="field"><label for="pv-kommentar">{t('pv.kommentar')}</label><textarea id="pv-kommentar" rows="3" bind:value={kommentar}></textarea></div>
      <p class="quiet small">{[app.account?.anzeigename ?? app.account?.email, app.meiner?.beruf && t(`beruf.${app.meiner.beruf}`), t('beruf.selbst')].filter(Boolean).join(' · ')}</p>
      <Refusal error={pvFehler} />
    </form>
    {#snippet foot()}
      <span class="quiet">{t('pv.fuss')}</span>
      <button class="btn primary" form="pv-form">{t('pv.speichern')}</button>
    {/snippet}
  </Sheet>
{/if}

{#if s[2] === 'buchung' && s[3]}
  {#key s[3]}<Buchung buchungId={s[3]} close={zurueckZu} trail={[[m?.bezeichnung ?? t('nav.steuern'), zurueckZu]]} />{/key}
{/if}

<style>
  .kennzahlen td {
    vertical-align: baseline;
  }
  .lbl {
    display: inline-flex;
    flex-wrap: wrap;
    align-items: baseline;
    gap: var(--s1) var(--s3);
  }
  .mehr {
    font-size: var(--fs-xs);
    font-weight: var(--fw-regular);
    color: var(--ink-2);
    text-decoration: none;
  }
  .mehr:hover {
    text-decoration: underline;
  }
  tr.unter td {
    background: var(--chrome);
    font-size: var(--fs-sm);
  }
  .datum {
    display: inline-block;
    min-width: 7ch;
  }
  tr.summe td {
    font-weight: var(--fw-semibold);
  }
  .ergebnis td {
    padding-block: var(--s4);
    border-bottom: 0;
  }
  .h-ergebnis {
    font-size: var(--fs-xl);
  }
  .hero {
    font-size: var(--fs-hero);
    font-weight: var(--fw-bold);
    line-height: var(--lh-tight);
  }
  .offen ul li,
  .regeln li {
    display: flex;
    flex-wrap: wrap;
    gap: var(--s1) var(--s3);
    align-items: baseline;
    padding: var(--s1) 0;
  }
  .regeln {
    margin-top: var(--s5);
    padding: var(--s3) 0;
    border-top: var(--hairline);
    border-bottom: var(--hairline);
  }
  .regeln summary {
    cursor: pointer;
    font-weight: var(--fw-semibold);
  }
  .regeln li {
    justify-content: space-between;
    border-top: var(--hairline);
    font-size: var(--fs-sm);
  }
  .cta {
    margin-top: var(--s5);
  }
  .woanders {
    margin-top: var(--s4);
  }
  .versionen li {
    padding: var(--s1) 0;
  }
  @media (max-width: 760px) {
    .hero {
      font-size: var(--fs-title);
      color: var(--ink);
    }
    tr.gruppe th {
      display: block;
      width: 100%;
      background: none;
      padding: var(--s4) 0 0;
      color: var(--ink);
      font-size: var(--fs-md);
    }
    .kennzahlen tr {
      min-height: 0;
    }
    /* base left, tax right, as the two figures of one line */
    .kennzahlen td.num:last-child {
      margin-left: auto;
      color: var(--ink);
      font-weight: var(--fw-semibold);
    }
    .kennzahlen tfoot,
    .kennzahlen tfoot tr {
      display: flex;
      flex-wrap: wrap;
      justify-content: space-between;
      align-items: baseline;
    }
    .cta {
      position: sticky;
      bottom: calc(56px + env(safe-area-inset-bottom));
      margin: var(--s5) calc(-1 * var(--s4)) 0;
      padding: var(--s3) var(--s4);
      background: var(--bg);
      border-top: var(--hairline);
    }
    .cta .btn {
      flex: 1;
      min-height: 48px;
    }
  }
</style>
