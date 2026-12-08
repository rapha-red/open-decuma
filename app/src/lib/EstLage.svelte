<script lang="ts">
  // The household's situation (#65): per Person the main income and, for a job, the kind of workplace
  // and the job group; what does not occur at all. Stored as the Angabe `situation`; the instance's
  // plan (tax_return.questions) names what is asked next and which Anlagen, documents and
  // Werbungskosten apply. Sections ruled out leave the step bar and stay reachable below it.
  import { query, type Schemas } from './api'
  import { t } from './i18n.svelte'
  import type { Key } from './strings'
  import { est, angaben, setze, vorname, zwei, JAHR } from './est.svelte'

  type Situation = Schemas['EstSituation']
  type Plan = Schemas['EstPlan']
  const e = $derived(est.e)
  const lage = $derived(((e ? angaben(e, 'situation')[0]?.werte : null) ?? {}) as Situation)
  let plan = $state<Plan | null>(null)
  $effect(() => {
    void e
    query('tax_return.questions', { year: JAHR }).then(
      (r) => (plan = r),
      () => (plan = null),
    )
  })

  const EINKOMMEN = ['employee', 'beamter', 'retiree', 'self_employed', 'keine'] as const
  const ORT = ['first_place', 'collection_point', 'wide_area', 'none'] as const
  const GRUPPE = ['office', 'field_sales', 'construction_site', 'driver', 'aircrew', 'care', 'teacher', 'public_service', 'delivery_forestry', 'arts_media', 'work_clothing'] as const
  const NICHT = ['children', 'capital', 'health', 'spenden'] as const
  const STAND = ['single', 'married', 'separated', 'divorced', 'widowed'] as const
  /** "ihr" for two Personen, "du" for one. */
  const tz = (k: string, v: Record<string, string> = {}) => t((zwei(e) ? k : k + '.du') as Key, v)

  type Inc = NonNullable<NonNullable<Situation['persons']>[number]['income']>[number]
  const job = (i: number): Inc | undefined => lage.persons?.[i]?.income?.[0]
  const art = (i: number) => (lage.persons?.[i]?.income ? (job(i)?.kind ?? 'keine') : '')
  /** Writes Person i's main income, keeping the other Persons. */
  function person(i: number, patch: Partial<Inc> | null) {
    const ps = [...(lage.persons ?? [])]
    while (ps.length <= i) ps.push({})
    ps[i] = { ...ps[i], income: patch === null ? [] : [{ ...(job(i) ?? {}), ...patch } as Inc] }
    setze('situation', null, { persons: ps })
  }
  const istNicht = (k: (typeof NICHT)[number]) =>
    k === 'spenden' ? Array.isArray(lage.provision) && !lage.provision.some((x) => x === 'church_member' || x === 'donations') : Array.isArray(lage[k]) && lage[k]!.length === 0
  function nicht(k: (typeof NICHT)[number], an: boolean) {
    setze('situation', null, { [k === 'spenden' ? 'provision' : k]: an ? [] : null })
  }
</script>

{#if e}
  <section class="lage" data-testid="lage">
    <h2 class="label">{tz('es.lage')}</h2>
    <label class="field stand"><span>{t('es.lage.stand')}</span>
      <select value={lage.household?.status ?? ''} onchange={(ev) => setze('situation', null, { household: { ...(lage.household ?? {}), status: ev.currentTarget.value } })}>
        <option value="" disabled>{t('es.pe.religion.offen')}</option>
        {#each STAND as x (x)}<option value={x}>{t(`es.lage.s.${x}` as Key)}</option>{/each}
      </select>
    </label>
    <div class="spalten">
      {#each e.persons as p, i (p.id)}
        <fieldset class="wahl">
          <legend>{t('es.lage.einkommen', { name: vorname(p.name) })}</legend>
          <select aria-label={t('es.lage.einkommen', { name: vorname(p.name) })} value={art(i)} onchange={(ev) => { const v = ev.currentTarget.value; person(i, v === 'keine' ? null : { kind: v as Inc['kind'] }) }}>
            <option value="" disabled>{t('es.pe.religion.offen')}</option>
            {#each EINKOMMEN as k (k)}<option value={k}>{t(`es.lage.e.${k}` as Key)}</option>{/each}
          </select>
          {#if art(i) === 'employee' || art(i) === 'beamter'}
            <label class="field"><span>{t('es.lage.ort')}</span>
              <select value={job(i)?.workplace ?? ''} onchange={(ev) => person(i, { workplace: ev.currentTarget.value as Inc['workplace'] })}>
                <option value="" disabled>{t('es.pe.religion.offen')}</option>
                {#each ORT as o (o)}<option value={o}>{t(`es.lage.o.${o}` as Key)}</option>{/each}
              </select>
            </label>
            <label class="field"><span>{t('es.lage.gruppe')}</span>
              <select value={job(i)?.job_group ?? ''} onchange={(ev) => person(i, { job_group: ev.currentTarget.value as Inc['job_group'] })}>
                <option value="" disabled>{t('es.pe.religion.offen')}</option>
                {#each GRUPPE as g (g)}<option value={g}>{t(`es.lage.g.${g}` as Key)}</option>{/each}
              </select>
            </label>
          {/if}
        </fieldset>
      {/each}
    </div>
    <fieldset>
      <legend class="label">{tz('es.lage.nicht')}</legend>
      {#each NICHT as k (k)}
        <label class="check"><input type="checkbox" checked={istNicht(k)} onchange={(ev) => nicht(k, ev.currentTarget.checked)} /> <span>{t(`es.lage.n.${k}` as Key)}</span></label>
      {/each}
    </fieldset>
    {#if plan}
      <div class="plan" data-testid="plan">
        {#if plan.next}<p><span class="status attn">{t('es.lage.naechste')}</span> {plan.next.label}</p>{/if}
        {#each [['forms', 'es.lage.anlagen'], ['documents', 'es.lage.unterlagen'], ['werbungskosten', 'es.lage.wk']] as const as [k, titel] (k)}
          {#if plan[k].length}
            <details open={k === 'werbungskosten'}>
              <summary>{t(titel)} ({plan[k].length})</summary>
              <ul class="plain small">{#each plan[k] as x, n (n)}<li>{x.label}</li>{/each}</ul>
            </details>
          {/if}
        {/each}
        {#each plan.open as o (o.code)}<p class="merke small">{o.text}</p>{/each}
      </div>
    {/if}
  </section>
{/if}

<style>
  .lage {
    margin-block: 1rem;
  }
  .spalten {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(16rem, 1fr));
    gap: 0.75rem;
  }
  .stand {
    display: grid;
    max-width: 24rem;
    margin-bottom: 0.75rem;
  }
  .wahl {
    display: grid;
    gap: 0.5rem;
  }
  .plan {
    border-left: 3px solid var(--accent, currentColor);
    padding-left: 0.75rem;
    margin-top: 0.75rem;
  }
  .plan ul {
    margin: 0.25rem 0 0.5rem;
  }
</style>
