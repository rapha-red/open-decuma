<script lang="ts">
  // "Zu erledigen": the open Vorgänge, Rückfragen first with their typed answers one tap away. An
  // answer that completes the Vorschlag books at once and the toast offers "Rückgängig".
  import { command, query, type Schemas } from '../lib/api'
  import { verwaltet, zaehlen } from '../lib/app.svelte'
  import { liste } from '../lib/liste'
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
  const schritt = (z: Z) => (typeof z.next_step === 'string' ? z.next_step : (z.next_step as { code: string }).code)

  async function laden() {
    try {
      const r = await query('inbox.list', { filter: { state: ['rueckfrage', 'vorgeschlagen', 'gelesen', 'neu'] }, sorting: '-created_at', per_page: 100 })
      zeilen = [...r.rows].sort((a, b) => Number(b.question_open) - Number(a.question_open) || Number(b.state === 'vorgeschlagen') - Number(a.state === 'vorgeschlagen'))
      const offen = zeilen.filter((z) => z.question_open)
      fragen = Object.fromEntries(await Promise.all(offen.map(async (z) => [z.case_id, await query('case.get', { case_id: z.case_id })])))
    } catch (e) {
      error = e
    }
  }
  laden()
  // Nothing to do and no API-Schlüssel yet: the empty state points to "Agent verbinden".
  let ohneSchluessel = $state(false)
  if (verwaltet()) liste('api_key.list', { pro: 1 }).then((r) => (ohneSchluessel = !r.gesamt), () => {})
  bestaetigungenLaden().catch((e) => (error = e))

  // Bestätigungen of a Regel the Freigaberichtlinie did not let it run alone: a person accepts or
  // declines. Identical ones are one row with a count; the answer applies to every one of them.
  const regeln = $derived(gruppiert(bestaetigungen.liste))
  async function entscheiden(g: Gruppe, ja: boolean) {
    error = null
    try {
      for (const b of g.liste) await command(ja ? 'confirmation.accept' : 'confirmation.reject', { bestaetigung_id: b.bestaetigung_id })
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
      const r = await command('question.answer', { question_id: rueckfrageId, answer: code })
      zaehlen()
      if (r.buchung_id)
        toast(t('toast.gebucht'), async () => {
          await command('buchung.storno', { buchung_id: r.buchung_id! }, { begruendung: t('rueckgaengig.begruendung') }).catch((e) => (error = e))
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
  {#if ohneSchluessel}<p class="quiet">{t('erledigen.agent')} <a href="#/konto/automatisierung/schnittstellen/agent">{t('schnittstellen.tab.agent')}</a></p>{/if}
{:else}
  {@const oben = zeilen.find((z) => z.question_open)?.case_id}
  <h2 class="list-head"><span use:tip={t('erl.titel.tip')}>{t('erl.titel')}</span> · {offenGesamt()}</h2>
  <ul class="rows queue">
    {#each zeilen.filter((z) => z.question_open) as z (z.case_id)}
      {@const frage = fragen[z.case_id]?.questions.find((r) => r.state === 'offen')}
      <li class="antworten" data-testid="erledigen-zeile">
        <span class="status attn"><Term k="term.rueckfrage" /></span>
        <span class="was"><a href={href(`/startseite/erledigen/${z.case_id}`)}>{z.zeile}</a>{#if frage}<span class="quiet"><span class="sep">&nbsp;·&nbsp;</span>{frage.question}</span>{/if}</span>
        <span class="num">{z.amount != null ? geld(z.amount) : '–'}</span>
        <span class="aktion">
          {#if frage}
            {#each frage.antworten as a, i (a.code)}<button type="button" class="btn" class:primary={z.case_id === oben && i === 0} onclick={() => antworten(frage.question_id, a.code)}>{a.text}</button>{/each}
          {:else}
            <a class="btn" href={href(`/startseite/erledigen/${z.case_id}`)}>{t('schritt.beantworten')}<span class="sr"> {z.zeile}</span></a>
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
          <button type="button" class="btn" onclick={() => entscheiden(g, true)}>{g.liste.length > 1 ? t('erl.alle_annehmen', { n: g.liste.length }) : t('confirmation.accept')}</button>
          <button type="button" class="btn" onclick={() => entscheiden(g, false)}>{g.liste.length > 1 ? t('erl.alle_ablehnen', { n: g.liste.length }) : t('confirmation.reject')}</button>
        </span>
      </li>
    {/each}
    {#each zeilen.filter((z) => !z.question_open) as z (z.case_id)}
      <li data-testid="erledigen-zeile">
        <span class="status" class:an={z.state === 'vorgeschlagen'}>{#if z.state === 'vorgeschlagen'}<Term k="term.vorschlag" />{:else}{t(`zustand.${z.state}` as Key)}{/if}</span>
        <span class="was"><a href={href(`/startseite/erledigen/${z.case_id}`)}>{z.zeile}</a></span>
        <span class="num">{z.amount != null ? geld(z.amount) : '–'}</span>
        <span class="aktion"><a class="btn" href={href(`/startseite/erledigen/${z.case_id}`)}>{t(`schritt.${schritt(z)}` as Key)}<span class="sr"> {z.zeile}</span></a></span>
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
    /* an answer of a Rückfrage can be a sentence: it wraps inside the width */
    .aktion .btn {
      min-height: 44px;
      max-width: 100%;
      white-space: normal;
      text-align: left;
    }
  }
</style>
