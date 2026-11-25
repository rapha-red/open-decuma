<script lang="ts">
  // "Zu erledigen": the open Vorgänge, Rückfragen first with their typed answers one tap away. An
  // answer that completes the Vorschlag books at once and the toast offers "Rückgängig".
  import { command, query, type Schemas } from '../lib/api'
  import { zaehlen } from '../lib/app.svelte'
  import { t } from '../lib/i18n.svelte'
  import { href } from '../lib/router.svelte'
  import { toast } from '../lib/toast.svelte'
  import { geld, type Vorgang } from '../lib/buch'
  import type { Key } from '../lib/strings'
  import { tip } from '../lib/tip'
  import { bestaetigungen, bestaetigungenLaden, gruppiert, offenGesamt, type Gruppe } from '../lib/startseite.svelte'
  import Refusal from '../lib/Refusal.svelte'
  import Empty from '../lib/Empty.svelte'
  import Term from '../lib/Term.svelte'

  type Z = Schemas['Vorgangszeile']
  let zeilen = $state<Z[] | null>(null)
  let fragen = $state<Record<string, Vorgang>>({})
  let error = $state<unknown>(null)
  const schritt = (z: Z) => (typeof z.naechster_schritt === 'string' ? z.naechster_schritt : (z.naechster_schritt as { code: string }).code)

  async function laden() {
    try {
      const r = await query('eingang.liste', { filter: { zustand: ['rueckfrage', 'vorgeschlagen', 'gelesen', 'neu'] }, sortierung: '-erstellt_am', pro_seite: 100 })
      zeilen = [...r.zeilen].sort((a, b) => Number(b.rueckfrage_offen) - Number(a.rueckfrage_offen) || Number(b.zustand === 'vorgeschlagen') - Number(a.zustand === 'vorgeschlagen'))
      const offen = zeilen.filter((z) => z.rueckfrage_offen)
      fragen = Object.fromEntries(await Promise.all(offen.map(async (z) => [z.vorgang_id, await query('vorgang.lesen', { vorgang_id: z.vorgang_id })])))
    } catch (e) {
      error = e
    }
  }
  laden()
  bestaetigungenLaden().catch((e) => (error = e))

  // Bestätigungen of a Regel the Freigaberichtlinie did not let it run alone: a person accepts or
  // declines. Identical ones are one row with a count; the answer applies to every one of them.
  const regeln = $derived(gruppiert(bestaetigungen.liste))
  async function entscheiden(g: Gruppe, ja: boolean) {
    error = null
    try {
      for (const b of g.liste) await command(ja ? 'bestaetigung.annehmen' : 'bestaetigung.ablehnen', { bestaetigung_id: b.bestaetigung_id })
      toast(t(ja ? 'bestaetigung.angenommen' : 'bestaetigung.abgelehnt'))
    } catch (e) {
      error = e
    }
    zaehlen()
    await Promise.all([bestaetigungenLaden().catch((e) => (error = e)), laden()])
  }

  async function antworten(rueckfrageId: string, code: string) {
    error = null
    try {
      const r = await command('rueckfrage.beantworten', { rueckfrage_id: rueckfrageId, antwort: code })
      zaehlen()
      if (r.buchung_id)
        toast(t('toast.gebucht'), async () => {
          await command('buchung.stornieren', { buchung_id: r.buchung_id! }, { begruendung: t('rueckgaengig.begruendung') }).catch((e) => (error = e))
          zaehlen()
          laden()
        })
      else toast(t('toast.beantwortet'))
      await laden()
    } catch (e) {
      error = e
    }
  }
</script>

<h1 class="sr">{t('start.tab.erledigen')}</h1>
<Refusal {error} />
{#if !zeilen || !bestaetigungen.geladen}
  {#if !error}<p class="quiet" role="status">{t('erl.lade')}</p>{/if}
{:else if !zeilen.length && !regeln.length}
  <Empty title={t('erledigen.leer.titel')} text={t('erledigen.leer.text')}><a class="btn" href="#/startseite/scannen">{t('eingang.hochladen')}</a></Empty>
{:else}
  {@const oben = zeilen.find((z) => z.rueckfrage_offen)?.vorgang_id}
  <h2 class="list-head"><span use:tip={t('erl.titel.tip')}>{t('erl.titel')}</span> · {offenGesamt()}</h2>
  <ul class="rows queue">
    {#each zeilen.filter((z) => z.rueckfrage_offen) as z (z.vorgang_id)}
      {@const frage = fragen[z.vorgang_id]?.rueckfragen.find((r) => r.zustand === 'offen')}
      <li class="antworten" data-testid="erledigen-zeile">
        <span class="status attn"><Term k="term.rueckfrage" /></span>
        <span class="was"><a href={href(`/startseite/erledigen/${z.vorgang_id}`)}>{z.zeile}</a>{#if frage}<span class="quiet"><span class="sep">&nbsp;·&nbsp;</span>{frage.frage}</span>{/if}</span>
        <span class="num">{z.betrag != null ? geld(z.betrag) : '–'}</span>
        <span class="aktion">
          {#if frage}
            {#each frage.antworten as a, i (a.code)}<button type="button" class="btn" class:primary={z.vorgang_id === oben && i === 0} onclick={() => antworten(frage.rueckfrage_id, a.code)}>{a.text}</button>{/each}
          {:else}
            <a class="btn" href={href(`/startseite/erledigen/${z.vorgang_id}`)}>{t('schritt.beantworten')}<span class="sr"> {z.zeile}</span></a>
          {/if}
        </span>
      </li>
    {/each}
    {#each regeln as g (g.schluessel)}
      <li class="regel antworten" data-testid="bestaetigung">
        <span class="status attn"><Term k="term.regel" /></span>
        <span class="was"><a href={`#/konto/automatisierung/regeln/${g.regel_id}`}>{g.satz}</a>{#if g.liste.length > 1}<span class="quiet"><span class="sep">&nbsp;·&nbsp;</span>{t('erl.n_mal', { n: g.liste.length })}</span>{/if}</span>
        <span class="num">–</span>
        <span class="aktion">
          <button type="button" class="btn" onclick={() => entscheiden(g, true)}>{g.liste.length > 1 ? t('erl.alle_annehmen', { n: g.liste.length }) : t('bestaetigung.annehmen')}</button>
          <button type="button" class="btn" onclick={() => entscheiden(g, false)}>{g.liste.length > 1 ? t('erl.alle_ablehnen', { n: g.liste.length }) : t('bestaetigung.ablehnen')}</button>
        </span>
      </li>
    {/each}
    {#each zeilen.filter((z) => !z.rueckfrage_offen) as z (z.vorgang_id)}
      <li data-testid="erledigen-zeile">
        <span class="status" class:an={z.zustand === 'vorgeschlagen'}>{#if z.zustand === 'vorgeschlagen'}<Term k="term.vorschlag" />{:else}{t(`zustand.${z.zustand}` as Key)}{/if}</span>
        <span class="was"><a href={href(`/startseite/erledigen/${z.vorgang_id}`)}>{z.zeile}</a></span>
        <span class="num">{z.betrag != null ? geld(z.betrag) : '–'}</span>
        <span class="aktion"><a class="btn" href={href(`/startseite/erledigen/${z.vorgang_id}`)}>{t(`schritt.${schritt(z)}` as Key)}<span class="sr"> {z.zeile}</span></a></span>
      </li>
    {/each}
  </ul>
{/if}

<style>
  .queue > li {
    display: grid;
    grid-template-columns: 100px minmax(0, 1fr) 110px auto;
    gap: var(--s1) var(--s3);
    align-items: center;
    min-height: 56px;
    padding: var(--s2) 0;
    border-bottom: var(--hairline);
  }
  .was {
    min-width: 0;
  }
  .was a {
    font-weight: var(--fw-semibold);
  }
  .num {
    text-align: right;
    white-space: nowrap;
    font-variant-numeric: tabular-nums;
  }
  .aktion {
    display: flex;
    flex-wrap: wrap;
    gap: var(--s2);
    justify-content: flex-end;
  }
  /* a Rückfrage or a Regel offers answers: they sit on a line of their own under the question */
  .queue > li.antworten .aktion {
    grid-column: 2 / -1;
    grid-row: 2;
    justify-content: flex-start;
  }
  @media (max-width: 760px) {
    /* line one: what it is. line two: state, amount, the action */
    .queue > li {
      grid-template-columns: auto minmax(0, 1fr);
      padding: var(--s3) 0;
    }
    .was {
      grid-column: 1 / -1;
      grid-row: 1;
    }
    .was .quiet {
      display: block;
    }
    .sep {
      display: none;
    }
    .status {
      grid-row: 2;
    }
    .num {
      grid-row: 2;
      grid-column: 2;
      text-align: left;
    }
    .queue > li .aktion,
    .queue > li.antworten .aktion {
      grid-row: 3;
      grid-column: 1 / -1;
      justify-content: flex-start;
    }
    .aktion .btn {
      min-height: 44px;
    }
  }
</style>
