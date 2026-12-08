<script lang="ts">
  // "Daten vom Finanzamt abrufen" (#54): the Belege the tax administration holds for a Person,
  // fetched with her own ELSTER certificate. Each value shows its Anlage and Zeile; nothing counts
  // until the Person adopts it ("Übernehmen"), and a value that differs from an entered one shows
  // both. Only where the installation offers the way eric.
  import { command, query, type QueryResult } from './api'
  import { t } from './i18n.svelte'
  import { flag } from './app.svelte'
  import { tun, eur, vorname, JAHR, type Erklaerung } from './est.svelte'
  import Refusal from './Refusal.svelte'

  let { e }: { e: Erklaerung } = $props()
  type Liste = QueryResult<'prefill.list'>
  type W = Liste['documents'][number]['values'][number]
  let liste = $state<Liste | null>(null)
  let holt = $state<string | null>(null)
  let fehler = $state<unknown>(null)
  const an = $derived(flag('eric'))
  // Without a stored certificate the fetch cannot start: the button stays off and says where to store it.
  let zertifikat = $state<boolean | null>(null)
  $effect(() => {
    void e
    if (an) query('prefill.list', { year: JAHR }).then((x) => (liste = x), () => {})
  })
  $effect(() => {
    if (an) query('elster.status', {}).then((s) => (zertifikat = !!s.certificate), () => (zertifikat = false))
  })
  async function abrufen(person: string) {
    holt = person
    fehler = null
    try {
      liste = await command('prefill.fetch', { year: JAHR, person }, { idempotencyKey: crypto.randomUUID() })
    } catch (x) {
      fehler = x
    }
    holt = null
  }
  const uebernehmen = (id: string, fields?: string[]) => tun(() => command('prefill.adopt', { id, ...(fields ? { fields } : {}) }))
  const wert = (w: W) => (w.field === 'E0200002' ? w.value : eur(w.value))
  const offen = (d: Liste['documents'][number]) => d.values.some((w) => w.input_field && !w.adopted)
</script>

{#if an}
  <section class="block" id="abruf" data-testid="abruf">
    <h2 class="label">{t('es.ab.titel')}</h2>
    <p class="small">{t('es.ab.l')}</p>
    <div class="knoepfe">
      {#each e.persons as p (p.id)}
        <button type="button" class="btn" disabled={holt !== null || !zertifikat} onclick={() => abrufen(p.id)}>
          {holt === p.id ? t('es.ab.holt') : e.persons.length > 1 ? t('es.ab.do.fuer', { name: vorname(p.name) }) : t('es.ab.do')}
        </button>
      {/each}
    </div>
    {#if zertifikat === false}<p class="note attn" data-testid="abruf-ohne-zertifikat">{t('es.ab.ohne')} <a href="#/konto/unternehmen/elster">{t('elster.titel')}</a></p>{/if}
    {#if fehler}<Refusal error={fehler} />{/if}
    {#each liste?.documents ?? [] as d (d.id)}
      <div class="beleg" data-beleg={d.kind}>
        <h3 class="kopf">
          <span>{d.label}{#if d.issuer}<span class="quiet">{' · '}{d.issuer}</span>{/if}{#if e.persons.length > 1}<span class="quiet">{' · '}{vorname(e.persons.find((p) => p.id === d.person)?.name ?? '')}</span>{/if}</span>
          {#if offen(d)}<button type="button" class="btn primary" onclick={() => uebernehmen(d.id)}>{t('es.ab.alle')}</button>{/if}
        </h3>
        {#if d.values.length}
          <ul class="plain werte">
            {#each d.values as w (w.field)}
              <li data-feld={w.field}>
                <span>{t('es.ab.zeile', { anlage: w.form === 'N' ? 'Anlage N' : 'Anlage ' + w.form, zeile: w.line })}{#if w.number}<span class="quiet small">{' · '}{t('es.ab.nr', { nr: w.number })}</span>{/if}</span>
                <span class="num">
                  <strong>{wert(w)}</strong>
                  {#if w.entered !== null && w.entered !== undefined}<br /><span class="status attn small">{t('es.ab.eingetragen', { wert: w.field === 'E0200002' ? w.entered : eur(w.entered) })}</span>{/if}
                </span>
                <span class="actions">
                  {#if !w.input_field}<span class="small quiet">{t('es.ab.nur')}</span>
                  {:else if w.adopted}<span class="status an">{t('es.ab.uebernommen')}</span>
                  {:else}<button type="button" class="btn" onclick={() => uebernehmen(d.id, [w.field])}>{t('es.ab.ue')}</button>{/if}
                </span>
              </li>
            {/each}
          </ul>
        {:else}
          <p class="small quiet">{t('es.ab.leer')}</p>
        {/if}
      </div>
    {/each}
    {#if liste && !liste.documents.length && !holt}<p class="small quiet">{t('es.ab.keine')}</p>{/if}
  </section>
{/if}

<style>
  .label {
    font-size: var(--fs-md);
    margin: var(--s5) 0 var(--s2);
  }
  .knoepfe {
    display: flex;
    flex-wrap: wrap;
    gap: var(--s2);
    margin: var(--s2) 0 var(--s3);
  }
  .kopf {
    display: flex;
    flex-wrap: wrap;
    justify-content: space-between;
    align-items: center;
    gap: var(--s2);
    font-size: var(--fs-base);
    margin: var(--s4) 0 var(--s1);
  }
  .plain {
    list-style: none;
    margin: 0;
    padding: 0;
  }
  .werte li {
    display: grid;
    grid-template-columns: minmax(0, 1fr) auto 9rem;
    gap: var(--s2) var(--s4);
    align-items: start;
    padding: var(--s2) 0;
    border-bottom: var(--hairline);
  }
  .num {
    text-align: right;
    font-variant-numeric: tabular-nums;
  }
  .actions {
    display: flex;
    justify-content: flex-end;
    margin-top: 0;
  }
  @media (max-width: 760px) {
    .werte li {
      grid-template-columns: minmax(0, 1fr) auto;
    }
    .actions {
      grid-column: 1 / -1;
      justify-content: flex-start;
    }
  }
</style>
