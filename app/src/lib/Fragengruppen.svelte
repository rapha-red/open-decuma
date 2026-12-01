<script lang="ts">
  // Eingang: the open questions one answer fits (same kind, issuer and facts); each is answered and
  // logged on its own (command.batch). A question that needs a look at its Beleg is not here.
  import { query, type Schemas } from './api'
  import { t } from './i18n.svelte'
  import { geld } from './buch'
  import { sammeln, type Ergebnis } from './sammeln'

  let { reload = 0, fertig }: { reload?: number; fertig: (e: Ergebnis) => void } = $props()
  let gruppen = $state<Schemas['QuestionGroup'][]>([])
  let wahl = $state<Record<string, string>>({})
  let laeuft = $state(false)
  $effect(() => {
    void reload
    query('question.groups', {}).then((r) => (gruppen = r.groups), () => (gruppen = []))
  })
  const id = (g: Schemas['QuestionGroup']) => g.items[0].question_id
  async function antworten(g: Schemas['QuestionGroup']) {
    laeuft = true
    const answer = wahl[id(g)]
    const e = await sammeln('question.answer', g.items.map((x) => ({ name: x.line, href: `#/eingang/${x.case_id}`, seen: x.seen, payload: { question_id: x.question_id, answer } })))
    laeuft = false
    fertig(e)
  }
</script>

{#if gruppen.length}
  <section class="gruppen" aria-labelledby="fg-t">
    <h2 id="fg-t">{t('gruppe.titel')}</h2>
    <p class="quiet">{t('gruppe.lead')}</p>
    {#each gruppen as g (id(g))}
      <div class="gruppe">
        <p class="kopf"><strong>{g.issuer}</strong><span>{t('gruppe.n', { n: g.count, summe: geld(g.total) })}{#if g.without_total} {t('sammel.ohne', { n: g.without_total })}{/if}</span></p>
        <details>
          <summary>{t('gruppe.zeigen')}</summary>
          <ul>{#each g.items as x (x.question_id)}<li><a href={`#/eingang/${x.case_id}`}>{x.line}</a><span>{geld(x.amount, x.currency)}</span></li>{/each}</ul>
        </details>
        <fieldset class="antworten">
          <legend>{g.question}</legend>
          {#each g.answers as a (a.code)}
            <label><input type="radio" name={`g-${id(g)}`} value={a.code} bind:group={wahl[id(g)]} /> {a.text}</label>
          {/each}
        </fieldset>
        <button type="button" class="btn" disabled={laeuft || !wahl[id(g)]} onclick={() => antworten(g)}>{t('gruppe.antworten', { n: g.count })}</button>
      </div>
    {/each}
  </section>
{/if}

<style>
  .gruppen {
    margin-bottom: var(--s5);
  }
  h2 {
    font-size: inherit;
    margin: 0;
  }
  .gruppe {
    padding: var(--s3) 0;
    border-top: 1px solid var(--line);
  }
  .kopf,
  .gruppe li {
    display: flex;
    flex-wrap: wrap;
    justify-content: space-between;
    gap: var(--s1) var(--s3);
    margin: 0;
  }
  summary {
    cursor: pointer;
    min-height: 44px;
    align-content: center;
  }
  ul {
    padding: 0;
  }
  .antworten {
    display: flex;
    flex-wrap: wrap;
    gap: 0 var(--s4);
    border: 0;
    padding: 0;
    margin: 0 0 var(--s2);
  }
  .antworten label {
    display: flex;
    align-items: center;
    gap: var(--s2);
    min-height: 44px;
  }
  @media (max-width: 760px) {
    .antworten label {
      flex-basis: 100%;
    }
  }
</style>
