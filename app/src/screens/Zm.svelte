<script lang="ts">
  // One Zusammenfassende Meldung: state, Frist and the next step; the Rückfrage for turnovers
  // without a USt-IdNr. of the Kunde and a difference to a transmitted Voranmeldung above the
  // lines; one row per USt-IdNr. and kind, each opening its Buchungen; the sum closes the table (no
  // payment). After an Übermittlung the lines a Berichtigung transmits.
  import { t, datum } from '../lib/i18n.svelte'
  import { route, href, seg } from '../lib/router.svelte'
  import { tip } from '../lib/tip'
  import { geld } from '../lib/buch'
  import type { Key } from '../lib/strings'
  import { zmLesen, zustandText, zustandKlasse, type Zm } from '../lib/steuern'
  import Naechster from '../lib/Naechster.svelte'
  import Refusal from '../lib/Refusal.svelte'
  import FristZeile from '../lib/FristZeile.svelte'
  import Crumbs from '../lib/Crumbs.svelte'
  import Buchung from './Buchung.svelte'

  let { id }: { id: string } = $props()
  const s = $derived(seg())
  let z = $state<Zm | null>(null)
  let error = $state<unknown>(null)
  const laden = () => zmLesen(id).then((x) => (z = x), (e) => (error = e))
  laden()

  const ARTEN = ['L', 'S', 'D'] as const
  const offen = $derived(route.query.zeile)
  const schluessel = (l: Zm['zeilen'][number]) => `${l.ust_idnr}:${l.art}`
  const auf = (l: Zm['zeilen'][number]) => href(`/steuern/${id}`, { zeile: offen === schluessel(l) ? undefined : schluessel(l) })
  const zurueckZu = $derived(href(`/steuern/${id}`, { zeile: route.query.zeile }))
  const freigabe = $derived(`#/steuern/${z?.meldung ?? id}/freigabe`)
  const cta = $derived(z?.zustand === 'uebermittelt' ? 'meldung.cta.protokoll' : z?.zustand === 'freigegeben' ? 'meldung.cta.ticket' : z?.zustand === 'berichtigung_noetig' ? 'meldung.cta.again' : 'meldung.cta')
</script>

<!-- the page frame of a Meldung: side padding like the Voranmeldung -->
<section class="page">
<Crumbs trail={[[t('nav.steuern'), '#/steuern/meldungen']]} current={z?.bezeichnung ?? id} />
<Refusal {error} />
{#if z}
  <header class="kopf">
    <span class="status {zustandKlasse(z.zustand as never, z.naechster_schritt.code)}" data-testid="zustand">{zustandText(z.zustand as never, z.naechster_schritt.code)}</span>
    <h2>{z.bezeichnung}</h2>
    <p class="small quiet">{datum(z.von)} – {datum(z.bis)}{#if z.berichtigung_bis}{' · '}{t('zm.berichtigung.bis', { datum: datum(z.berichtigung_bis) })}{/if}</p>
    {#if z.frist}<FristZeile frist={z.frist} />{/if}
  </header>

  <Naechster text={z.naechster_schritt.text} attn={!!z.freigabe_fehlt} />

  {#if z.ohne_ustid.length}
    <section class="note attn" data-testid="ohne-ustid">
      <p><strong>{t('zm.ohne.titel')}</strong></p>
      <p class="small">{t('zm.ohne.text')}</p>
      <ul class="plain small">
        {#each z.ohne_ustid as p (p.buchung_id + p.betrag)}<li><a href={href(`/steuern/${id}/buchung/${p.buchung_id}`, { zeile: route.query.zeile })}>{p.nummer}</a> · {datum(p.datum)} · {p.text} · {geld(p.betrag)}</li>{/each}
      </ul>
    </section>
  {/if}
  {#each z.abgleich as a (a.voranmeldung + a.kennzahl)}
    <p class="note attn" data-testid="abgleich">{t('zm.abgleich', { kz: a.kennzahl, va: a.voranmeldung, alt: a.uebermittelt ?? '0', neu: a.berechnet ?? '0' })}{#if a.buchungen.length}{' · '}{t('zm.buchungen', { n: a.buchungen.length })}: {a.buchungen.join(', ')}{/if}</p>
  {/each}
  {#each z.uebermittelt as u (u.version)}<p class="note">{t('zm.gesendet', { n: u.version, datum: u.uebermittelt_am ? datum(u.uebermittelt_am) : '', ticket: u.transferticket ?? '' })}</p>{/each}
  {#if z.version > 1 && z.zustand !== 'uebermittelt'}
    <section class="note" data-testid="berichtigung">
      <p><strong use:tip={t('zm.berichtigung.tip')}>{t('zm.berichtigung')}</strong></p>
      <ul class="plain small mono">{#each z.meldezeilen as m (m.ust_idnr + m.art)}<li>{m.ust_idnr} · {m.art} · {geld(m.betrag)}</li>{/each}</ul>
    </section>
  {/if}

  <div class="table">
    <table aria-label={z.bezeichnung}>
      <thead><tr><th scope="col"><span use:tip={t('zm.id.tip')}>{t('zm.ust_idnr')}</span></th><th scope="col" class="num">{t('zm.betrag')}</th></tr></thead>
      {#each ARTEN as art (art)}
        {@const zeilen = z.zeilen.filter((l) => l.art === art)}
        {#if zeilen.length}
          <tbody>
            <tr class="gruppe"><th colspan="2" scope="colgroup"><span use:tip={t('zm.art.tip')}>{t(`zm.art.${art}` as Key)}</span></th></tr>
            {#each zeilen as l (schluessel(l))}
              <tr data-testid={'zeile-' + schluessel(l)}>
                <td class="first">
                  <span class="mono">{l.ust_idnr}</span>
                  {#if !l.bestaetigt}<button type="button" class="mark term" use:tip={t('zm.nicht_bestaetigt.tip')}>{t('zm.nicht_bestaetigt')}</button>{/if}
                  <a class="link-btn" href={auf(l)} aria-expanded={offen === schluessel(l)}>{l.posten.length === 1 ? t('zm.buchung') : t('zm.buchungen', { n: l.posten.length })}</a>
                </td>
                <td class="num amount">{geld(l.betrag)}</td>
              </tr>
              {#if offen === schluessel(l)}
                {#each l.posten as p, i (i)}
                  <tr class="unter"><td class="first quiet"><a href={href(`/steuern/${id}/buchung/${p.buchung_id}`, { zeile: route.query.zeile })}>{p.nummer}</a> · {datum(p.meldedatum)} · {p.text}</td><td class="num">{geld(p.betrag)}</td></tr>
                {/each}
              {/if}
            {/each}
          </tbody>
        {/if}
      {/each}
      <tfoot>
        <tr class="ergebnis"><td><span use:tip={t('zm.sum.tip')}>{t('zm.sum')}</span></td><td class="num amount" data-testid="summe">{geld(z.summe)}</td></tr>
      </tfoot>
    </table>
    {#if !z.zeilen.length}<p class="quiet">{t('zm.leer')}</p>{/if}
  </div>

  <div class="actions left cta">
    {#if z.freigabe_fehlt && z.zustand !== 'uebermittelt' && z.zustand !== 'freigegeben'}
      <button type="button" class="btn primary" disabled>{t(cta as Key)}</button>
      <span class="small quiet" data-testid="fehlt">{z.freigabe_fehlt.text}</span>
    {:else}
      <a class="btn primary" href={freigabe}>{t(cta as Key)}</a>
    {/if}
  </div>
{/if}
</section>

{#if s[2] === 'buchung' && s[3]}
  {#key s[3]}<Buchung buchungId={s[3]} close={zurueckZu} trail={[[z?.bezeichnung ?? t('nav.steuern'), zurueckZu]]} />{/key}
{/if}

<style>
  .kopf {
    margin: var(--s3) 0 var(--s4);
  }
  .kopf h2 {
    margin: var(--s1) 0;
  }
  td.first {
    display: flex;
    flex-wrap: wrap;
    align-items: baseline;
    gap: var(--s1) var(--s3);
  }
  .gruppe th {
    text-align: left;
    font-weight: var(--fw-semibold);
    padding-top: var(--s4);
  }
  .unter td {
    background: var(--chrome);
    font-size: var(--fs-sm);
  }
  .ergebnis td {
    font-weight: var(--fw-semibold);
  }
  .cta {
    margin-top: var(--s5);
    align-items: center;
  }
  .plain {
    list-style: none;
    padding: 0;
    margin: var(--s2) 0 0;
  }
  @media (max-width: 760px) {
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
