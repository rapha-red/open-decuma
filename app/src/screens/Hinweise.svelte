<script lang="ts">
  // Hinweise of the Unternehmen: what the engine computes by rule from the books, in every tier
  // (D-252, D-284), each with the place it comes from one step away. A Hinweis decides nothing.
  // Today these are the notes of the open Meldungen and of the checks of the Jahresabschluss.
  import { query } from '../lib/api'
  import { t } from '../lib/i18n.svelte'
  import { geld } from '../lib/buch'
  import { heute } from '../lib/mandant'
  import { lesen, meldungListe, type Meldung } from '../lib/steuern'
  import Refusal from '../lib/Refusal.svelte'

  type H = { code: string; text: string; betrag: string | null; anzahl: number; href: string; von: string }
  let liste = $state<H[] | null>(null)
  let error = $state<unknown>(null)

  async function laden() {
    const jahr = Number(heute().slice(0, 4))
    const [{ zeilen }, ...jahre] = await Promise.all([meldungListe(), ...[jahr, jahr - 1].map((j) => query('abschluss.arbeitsmappe', { jahr: j }).then((am) => ({ j, am }), () => null))])
    // the open Meldungen, the latest first; the same note of several periods is one row
    const offen = zeilen.filter((z) => z.zustand === 'entwurf' || z.zustand === 'berichtigung_noetig').sort((a, b) => b.bis.localeCompare(a.bis)).slice(0, 8)
    const ms = await Promise.all(offen.map((z) => lesen<Meldung>('meldung.lesen', { meldung: z.meldung }).then((m) => ({ z, m }), () => null)))
    const out = new Map<string, H>()
    for (const x of ms) {
      for (const h of x?.m.hinweise ?? []) {
        const e = out.get(h.code)
        if (e) e.anzahl++
        else out.set(h.code, { code: h.code, text: h.text, betrag: null, anzahl: 1, href: `#/steuern/${x!.z.meldung}`, von: x!.z.bezeichnung })
      }
    }
    for (const y of jahre) {
      for (const p of y?.am.pruefungen.filter((p) => p.stand === 'hinweis') ?? []) {
        const k = `${p.schluessel}-${y!.j}`
        out.set(k, { code: k, text: p.text, betrag: p.betrag == null ? null : String(p.betrag), anzahl: 1, href: `#/steuern/jahresabschluss/${y!.j}/vorbereiten`, von: t('ja.titel', { jahr: y!.j }) })
      }
    }
    liste = [...out.values()]
  }
  laden().catch((e) => ((error = e), (liste = [])))
</script>

<Refusal {error} />
{#if liste === null}
  <p class="quiet" aria-live="polite">{t('steuern.laedt')}</p>
{:else if !liste.length}
  <p class="quiet" data-testid="hinweise-leer">{t('hw.leer')}</p>
{:else}
  <h2 class="list-head"><span>{t('steuern.hinweise')}</span></h2>
  <ul class="rows hinweise" data-testid="hinweise">
    {#each liste as h (h.code)}
      <li data-hinweis={h.code}>
        <span>
          <a class="strong" href={h.href}>{h.text}</a>
          <br /><span class="small quiet">{t('hw.quelle')}: {h.von}{#if h.anzahl > 1}{' · '}{t('hw.mehrere', { n: h.anzahl })}{/if}</span>
        </span>
        <span class="num">{h.betrag === null ? '' : geld(h.betrag)}</span>
        <a class="btn" href={h.href}>{t('frist.oeffnen')}</a>
      </li>
    {/each}
  </ul>
  <p class="small quiet">{t('hw.foot')}</p>
{/if}

<style>
  .hinweise > li {
    display: grid;
    grid-template-columns: minmax(0, 1fr) 130px auto;
    gap: var(--s4);
    align-items: center;
    padding: var(--s3) 0;
    border-bottom: var(--hairline);
  }
  .strong {
    font-weight: var(--fw-semibold);
    text-decoration: none;
  }
  .strong:hover {
    text-decoration: underline;
  }
  @media (max-width: 760px) {
    .hinweise > li {
      grid-template-columns: minmax(0, 1fr) auto;
    }
    .hinweise > li > :first-child {
      grid-column: 1 / -1;
    }
  }
</style>
