<script lang="ts" module>
  /** Questions whose answers carry an explaining line. */
  const ZEILEN: Record<string, true> = Object.fromEntries(
    ['workplace.first_place', 'workplace.collection_point', 'workplace.wide_area', 'workplace.none', 'home_office.days', 'home_office.no_other_workplace', 'home_office.center'].map((k) => [`es.lage.${k}.l`, true]),
  )
</script>

<script lang="ts">
  // The household's situation (#65) as an interview: one question at a time, the one the instance's
  // plan (tax_return.questions) names next; earlier answers stay as a transcript with "Ändern", and
  // under each answer that applies the questions it makes relevant. Stored as the Angabe
  // `situation`; the plan names the Anlagen, documents and Werbungskosten that follow. The screen
  // decides nothing about tax: the order and the consequences come from the plan.
  import { untrack } from 'svelte'
  import { query, type Schemas } from './api'
  import { t } from './i18n.svelte'
  import type { Key } from './strings'
  import Icon from './Icon.svelte'
  import { est, angaben, setze, vorname, zwei, JAHR } from './est.svelte'

  type Situation = Schemas['EstSituation']
  type Plan = Schemas['EstPlan']
  type PS = NonNullable<Situation['persons']>[number]
  type Inc = NonNullable<PS['income']>[number]
  type Kind = NonNullable<Situation['children']>[number]
  type Health = NonNullable<Situation['health']>[number]
  type Capital = NonNullable<Situation['capital']>[number]
  type Abroad = NonNullable<Situation['abroad']>[number]
  type Feld = keyof Situation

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

  // The answers of each question (enum values of the situation, kb wording in the strings).
  const OPT: Record<string, readonly string[]> = {
    marital_status: ['single', 'married', 'separated', 'divorced', 'widowed'],
    income: ['employee', 'beamter', 'pensioner', 'retiree', 'minijob', 'wage_replacement', 'side_activity', 'self_employed', 'occasional'],
    workplace: ['first_place', 'collection_point', 'wide_area', 'none'],
    home_office: ['no', 'days', 'no_other_workplace', 'center'],
    health: ['disability', 'survivor', 'care_of_relative', 'costs'],
    housing: ['tenant', 'owner', 'energy_renovation', 'move_for_work'],
    capital: ['domestic_withheld', 'without_deduction', 'holding', 'sale', 'crypto_yield'],
    letting: ['property', 'holiday_flat', 'subletting', 'office_to_employer'],
    provision: ['private_insurance', 'riester', 'basisrente', 'church_member', 'donations', 'vl'],
    abroad: ['wages_abroad', 'cross_border_commuter'],
    events: ['marriage', 'separation', 'divorce', 'death_of_partner', 'birth', 'child_milestone', 'job_change', 'job_change_with_move', 'second_job_concurrent', 'wage_replacement', 'retirement_start', 'move', 'property_change', 'disability_established'],
  }
  /** Questions answered with several choices (or none of them). */
  const MEHRERE = ['income', 'health', 'housing', 'capital', 'letting', 'provision', 'abroad', 'events']
  /** Yes/no questions. */
  const JA_NEIN = ['education', 'second_household', 'children', 'supported']
  const GRUPPE = ['office', 'field_sales', 'construction_site', 'driver', 'aircrew', 'care', 'teacher', 'public_service', 'delivery_forestry', 'arts_media', 'work_clothing']
  const MARKS = ['G', 'aG', 'Bl', 'TBl', 'H']
  /** Household-level answers that are lists of objects with a `kind` (the others are plain lists). */
  const MIT_KIND = ['health', 'capital', 'abroad']
  const FELD: Record<string, Feld> = { supported: 'supported_persons' }

  const L = (k: string) => t(k as Key)
  /** "ihr" for two Personen, "du" for one. */
  const tz = (k: string, v: Record<string, string> = {}) => t((zwei(e) ? k : k + '.du') as Key, v)
  const name = (i: number | null | undefined) => vorname(e?.persons[i ?? 0]?.name ?? '')
  /** Questions of one Person name her; household questions address "ihr" or "du". */
  const frageText = (code: string, i: number | null | undefined) =>
    ['income', 'workplace', 'education', 'home_office', 'second_household'].includes(code)
      ? t(`es.lage.q.${code}` as Key, { name: name(i) })
      : ['marital_status', 'children', 'supported', 'housing', 'letting'].includes(code)
        ? tz(`es.lage.q.${code}`)
        : L(`es.lage.q.${code}`)

  // --- Writing -----------------------------------------------------------------------------------
  const set = (patch: Record<string, unknown>) => setze('situation', null, patch)
  const ps = (i: number): PS => lage.persons?.[i] ?? {}
  function setP(i: number, patch: Partial<PS>) {
    // Every Person of the household has an entry, so the plan asks each of them.
    const v = [...(lage.persons ?? [])]
    while (v.length < Math.max(i + 1, e?.persons.length ?? 0)) v.push({})
    v[i] = { ...v[i], ...patch }
    set({ persons: v })
  }
  function setInc(i: number, j: number, patch: Partial<Inc> | null) {
    const inc = [...(ps(i).income ?? [])]
    if (patch === null) inc.splice(j, 1)
    else inc[j] = { ...inc[j], ...patch }
    setP(i, { income: inc })
  }
  /** One entry of a household list changed (null: removed). */
  function setListe<T>(f: Feld, n: number, patch: Partial<T> | null) {
    const v = [...((lage[f] as T[] | null | undefined) ?? [])]
    if (patch === null) v.splice(n, 1)
    else v[n] = { ...v[n], ...patch }
    set({ [f]: v })
  }
  const jobs = (i: number) => (ps(i).income ?? []).map((x, j) => [x, j] as const).filter(([x]) => x.kind === 'employee' || x.kind === 'beamter')
  // The Dienstverhältnis whose workplace is asked: the first without one, as the plan settles it.
  const ohneOrt = (x: Inc) => !x.workplace && !x.assigned_place && !x.meets_at_depot && !(x.job_group === 'care' && x.care_setting === 'ambulant' && x.same_patients_daily != null)

  // --- The question ------------------------------------------------------------------------------
  type Frage = { code: string; person: number | null }
  const frage = $derived<Frage | null>(
    plan?.next ? { code: plan.next.code, person: plan.next.person ?? null } : plan && lage.events == null ? { code: 'events', person: null } : null,
  )
  let wahl = $state<string[]>([])
  let heading = $state<HTMLElement>()
  // After an answer the next question takes the focus, so keyboard and screen reader users follow.
  let fokus = false
  $effect(() => {
    void frage?.code
    void frage?.person
    untrack(() => {
      wahl = []
      if (fokus) heading?.focus()
    })
  })

  /** Writes one answer of the current question. */
  function antworten(f: Frage, v: string | string[] | boolean) {
    fokus = true
    const i = f.person ?? 0
    switch (f.code) {
      case 'marital_status':
        return set({ household: { status: v as NonNullable<Situation['household']>['status'] } })
      case 'income':
        return setP(i, { income: (v as string[]).map((kind) => ({ kind }) as Inc) })
      case 'workplace': {
        const j = jobs(i).find(([x]) => ohneOrt(x))?.[1] ?? 0
        return setInc(i, j, { workplace: v as Inc['workplace'] })
      }
      case 'education':
        return setP(i, { education: v ? [{}] : [] })
      case 'home_office':
        return setP(i, { home_office: { kind: v as NonNullable<PS['home_office']>['kind'] } })
      case 'second_household':
        return setP(i, { second_household: v as boolean })
      case 'children':
      case 'supported':
        return set({ [FELD[f.code] ?? f.code]: v ? [{}] : [] })
      default:
        return set({ [f.code]: MIT_KIND.includes(f.code) ? (v as string[]).map((kind) => ({ kind })) : v })
    }
  }

  // --- The transcript ----------------------------------------------------------------------------
  type Zeile = { code: string; person: number | null; job?: number; antwort: string; weg: () => unknown }
  const liste = (v: unknown[], code: string) => (v.length ? v.map((x) => L(`es.lage.${code}.${typeof x === 'string' ? x : (x as { kind: string }).kind}`)).join(', ') : L('es.lage.keine'))
  const jn = (b: boolean) => L(b ? 'es.lage.ja' : 'es.lage.nein')
  const zeilen = $derived.by(() => {
    const z: Zeile[] = []
    if (!e) return z
    if (lage.household) z.push({ code: 'marital_status', person: null, antwort: L(`es.lage.marital_status.${lage.household.status}`), weg: () => set({ household: null }) })
    e.persons.forEach((_, i) => {
      const p = ps(i)
      if (p.income) z.push({ code: 'income', person: i, antwort: p.income.length ? liste(p.income, 'income') : L('es.lage.income.keine'), weg: () => setP(i, { income: null }) })
      for (const [x, j] of jobs(i))
        if (x.workplace) z.push({ code: 'workplace', person: i, job: j, antwort: L(`es.lage.workplace.${x.workplace}`), weg: () => setInc(i, j, { workplace: null }) })
      if (p.education) z.push({ code: 'education', person: i, antwort: jn(p.education.length > 0), weg: () => setP(i, { education: null }) })
      if (p.home_office) z.push({ code: 'home_office', person: i, antwort: L(`es.lage.home_office.${p.home_office.kind}`), weg: () => setP(i, { home_office: null }) })
      if (p.second_household != null) z.push({ code: 'second_household', person: i, antwort: jn(p.second_household), weg: () => setP(i, { second_household: null }) })
    })
    for (const code of ['children', 'supported', 'health', 'housing', 'capital', 'letting', 'provision', 'abroad', 'events']) {
      const f = FELD[code] ?? (code as Feld)
      const v = lage[f] as unknown[] | null | undefined
      if (v == null) continue
      z.push({ code, person: null, antwort: JA_NEIN.includes(code) ? jn(v.length > 0) : liste(v, code), weg: () => set({ [f]: null }) })
    }
    return z
  })

  // --- Small fields ------------------------------------------------------------------------------
  const zahl = (s: string) => (s.trim() === '' ? null : Math.max(0, Math.trunc(Number(s))))
  const betrag = (s: string) => (s.trim() === '' ? null : s.trim().replace(',', '.'))
  const inEuro = (v: string | number | null | undefined) => (v == null ? '' : String(v))
</script>

{#snippet janein(label: string, v: boolean | null | undefined, schreiben: (x: boolean | null) => unknown)}
  <label class="field"><span>{label}</span>
    <select value={v == null ? '' : String(v)} onchange={(ev) => schreiben(ev.currentTarget.value === '' ? null : ev.currentTarget.value === 'true')}>
      <option value="">{t('es.lage.offen')}</option>
      <option value="true">{t('es.lage.ja')}</option>
      <option value="false">{t('es.lage.nein')}</option>
    </select>
  </label>
{/snippet}

{#snippet haken(label: string, v: boolean | null | undefined, schreiben: (x: boolean) => unknown)}
  <label class="check"><input type="checkbox" checked={!!v} onchange={(ev) => schreiben(ev.currentTarget.checked)} /> <span>{label}</span></label>
{/snippet}

{#snippet nummer(label: string, v: number | null | undefined, schreiben: (x: number | null) => unknown)}
  <label class="field"><span>{label}</span><input type="number" min="0" inputmode="numeric" value={v ?? ''} onchange={(ev) => schreiben(zahl(ev.currentTarget.value))} /></label>
{/snippet}

{#snippet wahlfeld(label: string, v: string | null | undefined, optionen: readonly string[], prefix: string, schreiben: (x: string | null) => unknown)}
  <label class="field"><span>{label}</span>
    <select value={v ?? ''} onchange={(ev) => schreiben(ev.currentTarget.value || null)}>
      <option value="">{t('es.lage.offen')}</option>
      {#each optionen as o (o)}<option value={o}>{L(`${prefix}.${o}`)}</option>{/each}
    </select>
  </label>
{/snippet}

<!-- The questions an answer makes relevant. -->
{#snippet details(z: Zeile)}
  {@const i = z.person ?? 0}
  {#if z.code === 'marital_status' && lage.household}
    {@const h = lage.household}
    {#if h.status === 'married'}
      {@render haken(L('es.lage.f.apart_for_work'), h.apart_for_work, (x) => set({ household: { ...h, apart_for_work: x } }))}
      {@render haken(L('es.lage.f.assessment_chosen'), h.assessment_chosen, (x) => set({ household: { ...h, assessment_chosen: x } }))}
    {:else if h.status === 'separated' || h.status === 'divorced'}
      {@render wahlfeld(L('es.lage.f.maintenance'), h.maintenance, ['paid', 'received'], 'es.lage.maintenance', (x) => set({ household: { ...h, maintenance: x as typeof h.maintenance } }))}
    {:else if h.status === 'widowed'}
      {@render haken(L('es.lage.f.return_for_deceased'), h.return_for_deceased, (x) => set({ household: { ...h, return_for_deceased: x } }))}
    {/if}
  {:else if z.code === 'income'}
    {#each ps(i).income ?? [] as x, j (j)}
      <div class="eintrag">
        <p class="kopf"><strong>{L(`es.lage.income.${x.kind}`)}</strong> <button type="button" class="link-btn" onclick={() => setInc(i, j, null)}>{t('es.lage.entfernen')}<span class="sr"> {L(`es.lage.income.${x.kind}`)}</span></button></p>
        {#if x.kind === 'employee' || x.kind === 'beamter'}
          {@render wahlfeld(L('es.lage.f.job_group'), x.job_group, GRUPPE, 'es.lage.job_group', (v) => setInc(i, j, { job_group: v as Inc['job_group'] }))}
        {/if}
        {#if x.kind === 'employee'}
          {@render janein(L('es.lage.f.lohnsteuerbescheinigung_transmitted'), x.lohnsteuerbescheinigung_transmitted, (v) => setInc(i, j, { lohnsteuerbescheinigung_transmitted: v }))}
          {@render janein(L('es.lage.f.special_lines'), x.special_lines, (v) => setInc(i, j, { special_lines: v }))}
          <label class="field"><span>{t('es.lage.f.werbungskosten')}</span><input inputmode="decimal" value={inEuro(x.werbungskosten)} onchange={(ev) => setInc(i, j, { werbungskosten: betrag(ev.currentTarget.value) })} /></label>
        {:else if x.kind === 'beamter'}
          {@render janein(L('es.lage.f.beihilfe'), x.beihilfe, (v) => setInc(i, j, { beihilfe: v }))}
        {:else if x.kind === 'minijob'}
          {@render janein(L('es.lage.f.flat_taxed'), x.flat_taxed, (v) => setInc(i, j, { flat_taxed: v }))}
        {:else if x.kind === 'wage_replacement'}
          {@render wahlfeld(L('es.lage.f.benefit'), x.benefit, ['unemployment', 'sick_pay', 'parental_allowance', 'short_time_work'], 'es.lage.benefit', (v) => setInc(i, j, { benefit: v as Inc['benefit'] }))}
          {@render janein(L('es.lage.f.on_lohnsteuerbescheinigung'), x.on_lohnsteuerbescheinigung, (v) => setInc(i, j, { on_lohnsteuerbescheinigung: v }))}
          <label class="field"><span>{t('es.lage.f.amount')}</span><input inputmode="decimal" value={inEuro(x.amount)} onchange={(ev) => setInc(i, j, { amount: betrag(ev.currentTarget.value) })} /></label>
        {:else if x.kind === 'side_activity'}
          {@render janein(L('es.lage.f.as_employee'), x.as_employee, (v) => setInc(i, j, { as_employee: v }))}
        {/if}
      </div>
    {/each}
    <label class="field"><span>{t('es.lage.f.add_income')}</span>
      <select value="" onchange={(ev) => { const k = ev.currentTarget.value; if (k) setInc(i, (ps(i).income ?? []).length, { kind: k as Inc['kind'] }) }}>
        <option value="">{t('es.pe.religion.offen')}</option>
        {#each OPT.income as k (k)}<option value={k}>{L(`es.lage.income.${k}`)}</option>{/each}
      </select>
    </label>
  {:else if z.code === 'workplace' && z.job != null}
    {@const j = z.job}
    {@const x = ps(i).income?.[j]}
    {#if x}
      {#if x.workplace === 'none'}{@render janein(L('es.lage.f.meets_at_depot'), x.meets_at_depot, (v) => setInc(i, j, { meets_at_depot: v }))}{/if}
      {#if x.workplace === 'collection_point' || (x.workplace === 'none' && x.meets_at_depot)}
        {@render janein(L('es.lage.f.daily_by_instruction'), x.daily_by_instruction, (v) => setInc(i, j, { daily_by_instruction: v }))}
        {@render janein(L('es.lage.f.multi_day_planned'), x.multi_day_planned, (v) => setInc(i, j, { multi_day_planned: v }))}
      {/if}
      {#if x.workplace === 'first_place'}{@render janein(L('es.lage.f.business_trips'), x.business_trips, (v) => setInc(i, j, { business_trips: v }))}{/if}
      {@render janein(L('es.lage.f.trips_abroad'), x.trips_abroad, (v) => setInc(i, j, { trips_abroad: v }))}
      {#if x.job_group === 'teacher'}{@render janein(L('es.lage.f.class_trips'), x.class_trips, (v) => setInc(i, j, { class_trips: v }))}{/if}
      {#if x.job_group === 'care'}
        {@render wahlfeld(L('es.lage.f.care_setting'), x.care_setting, ['stationary', 'ambulant'], 'es.lage.care_setting', (v) => setInc(i, j, { care_setting: v as Inc['care_setting'] }))}
        {#if x.care_setting === 'ambulant'}{@render janein(L('es.lage.f.same_patients_daily'), x.same_patients_daily, (v) => setInc(i, j, { same_patients_daily: v }))}{/if}
      {/if}
    {/if}
  {:else if z.code === 'education' && ps(i).education?.length}
    {@const a = ps(i).education![0]}
    {@const ed = (patch: object) => setP(i, { education: [{ ...a, ...patch }] })}
    {@const fr = (patch: object) => ed({ earlier: { ...(a.earlier ?? {}), ...patch } })}
    {@render haken(L('es.lage.f.in_employment'), a.in_employment, (v) => ed({ in_employment: v }))}
    {@render haken(L('es.lage.f.full_time_study'), a.full_time_study, (v) => ed({ full_time_study: v }))}
    {@render janein(L('es.lage.f.earlier_completed'), a.earlier?.completed, (v) => fr({ completed: v }))}
    {#if a.earlier?.completed}
      {@render nummer(L('es.lage.f.earlier_months'), a.earlier.months, (v) => fr({ months: v }))}
      {@render janein(L('es.lage.f.earlier_full_time'), a.earlier.full_time, (v) => fr({ full_time: v }))}
      {@render janein(L('es.lage.f.earlier_final_exam'), a.earlier.final_exam, (v) => fr({ final_exam: v }))}
    {/if}
  {:else if z.code === 'home_office' && ps(i).home_office && ps(i).home_office!.kind !== 'no'}
    {@const h = ps(i).home_office!}
    {@const ho = (patch: object) => setP(i, { home_office: { ...h, ...patch } })}
    {@render nummer(L('es.lage.f.days_home'), h.days_home, (v) => ho({ days_home: v }))}
    {@render nummer(L('es.lage.f.days_first_place'), h.days_first_place, (v) => ho({ days_first_place: v }))}
    {@render nummer(L('es.lage.f.working_days'), h.working_days, (v) => ho({ working_days: v }))}
    {@render haken(L('es.lage.f.equipment'), h.equipment, (v) => ho({ equipment: v }))}
  {:else if z.code === 'children' && lage.children?.length}
    {#each lage.children as k, n (n)}
      {@const ch = (patch: Partial<Kind>) => setListe<Kind>('children', n, patch)}
      <div class="eintrag">
        <p class="kopf"><strong>{t('es.lage.kind', { n: String(n + 1) })}</strong> <button type="button" class="link-btn" onclick={() => setListe('children', n, null)}>{t('es.lage.entfernen')}<span class="sr"> {t('es.lage.kind', { n: String(n + 1) })}</span></button></p>
        {@render nummer(L('es.lage.f.age'), k.age, (v) => ch({ age: v }))}
        {#each ['disability', 'childcare', 'away_for_education', 'private_school', 'insurance_paid', 'with_other_parent'] as const as f (f)}
          {@render haken(L(`es.lage.f.${f}`), k[f], (v) => ch({ [f]: v }))}
        {/each}
      </div>
    {/each}
    <button type="button" class="btn" onclick={() => setListe('children', lage.children!.length, {})}>{t('es.lage.kind.neu')}</button>
  {:else if z.code === 'supported' && lage.supported_persons?.length}
    {#each lage.supported_persons as x, n (n)}
      <div class="eintrag">
        <p class="kopf"><strong>{t('es.lage.person', { n: String(n + 1) })}</strong> <button type="button" class="link-btn" onclick={() => setListe('supported_persons', n, null)}>{t('es.lage.entfernen')}<span class="sr"> {t('es.lage.person', { n: String(n + 1) })}</span></button></p>
        {@render haken(L('es.lage.f.abroad_person'), x.abroad, (v) => setListe('supported_persons', n, { abroad: v }))}
      </div>
    {/each}
    <button type="button" class="btn" onclick={() => setListe('supported_persons', lage.supported_persons!.length, {})}>{t('es.lage.person.neu')}</button>
  {:else if z.code === 'health'}
    {#each lage.health ?? [] as x, n (n)}
      {#if x.kind === 'disability'}
        {@const hl = (patch: Partial<Health>) => setListe<Health>('health', n, patch)}
        {@render nummer(L('es.lage.f.degree'), x.degree, (v) => hl({ degree: v }))}
        <fieldset class="marks"><legend>{t('es.lage.f.marks')}</legend>
          {#each MARKS as m (m)}
            {@render haken(m, x.marks?.includes(m), (v) => hl({ marks: v ? [...(x.marks ?? []), m] : (x.marks ?? []).filter((y) => y !== m) }))}
          {/each}
        </fieldset>
        {@render haken(L('es.lage.f.pflegegrad_4_5'), x.pflegegrad_4_5, (v) => hl({ pflegegrad_4_5: v }))}
      {/if}
    {/each}
  {:else if z.code === 'capital'}
    {#each lage.capital ?? [] as x, n (n)}
      {#if x.kind === 'sale'}
        {@const cp = (patch: Partial<Capital>) => setListe<Capital>('capital', n, patch)}
        {@render wahlfeld(L('es.lage.f.asset'), x.asset, ['land', 'crypto', 'other'], 'es.lage.asset', (v) => cp({ asset: v as Capital['asset'] }))}
        <label class="field"><span>{t('es.lage.f.acquired')}</span><input type="date" value={x.acquired ?? ''} onchange={(ev) => cp({ acquired: ev.currentTarget.value || null })} /></label>
        <label class="field"><span>{t('es.lage.f.sold')}</span><input type="date" value={x.sold ?? ''} onchange={(ev) => cp({ sold: ev.currentTarget.value || null })} /></label>
      {/if}
    {/each}
  {:else if z.code === 'letting' && lage.letting?.includes('property')}
    {@render nummer(L('es.lage.f.properties'), lage.letting.filter((x) => x === 'property').length, (v) => set({ letting: [...Array(Math.max(1, v ?? 1)).fill('property'), ...lage.letting!.filter((x) => x !== 'property')] }))}
  {:else if z.code === 'abroad'}
    {#each lage.abroad ?? [] as x, n (n)}
      {#if x.kind === 'wages_abroad'}
        <label class="field"><span>{t('es.lage.f.state')}</span><input value={x.state ?? ''} onchange={(ev) => setListe<Abroad>('abroad', n, { state: ev.currentTarget.value.trim() || null })} /></label>
      {/if}
    {/each}
  {/if}
{/snippet}

{#if e}
  <section class="lage" data-testid="lage">
    <h2 class="label">{tz('es.lage')}</h2>
    <p class="quiet small">{tz('es.lage.sub')}</p>

    {#if zeilen.length}
      <ol class="transcript" aria-label={t('es.lage.bisher')}>
        {#each zeilen as z (z.code + z.person + (z.job ?? ''))}
          <li>
            <span class="quiet">{frageText(z.code, z.person)}</span> <strong>{z.antwort}</strong>
            <button type="button" class="link-btn" onclick={() => ((fokus = true), z.weg())}>{t('aktion.aendern')}<span class="sr"> {frageText(z.code, z.person)}</span></button>
            <div class="mehr">{@render details(z)}</div>
          </li>
        {/each}
      </ol>
    {/if}

    {#if frage}
      {#key frage.code + frage.person}
        <div class="frage" data-testid="frage">
          <h3 tabindex="-1" bind:this={heading}>{frageText(frage.code, frage.person)}</h3>
          {#if MEHRERE.includes(frage.code)}
            <div class="cards">
              {#each OPT[frage.code] as o (o)}
                <label class="card-btn mehr-wahl" class:on={wahl.includes(o)}>
                  <span class="card-title">{L(`es.lage.${frage.code}.${o}`)}</span>
                  <input type="checkbox" checked={wahl.includes(o)} onchange={(ev) => (wahl = ev.currentTarget.checked ? [...wahl, o] : wahl.filter((x) => x !== o))} />
                </label>
              {/each}
            </div>
            <p class="actions left">
              <button type="button" class="btn primary" disabled={!wahl.length} onclick={() => antworten(frage!, wahl)}>{t('es.lage.weiter')}</button>
              <button type="button" class="btn" onclick={() => antworten(frage!, [])}>{frage.code === 'income' ? t('es.lage.income.keine') : t('es.lage.nichts')}</button>
            </p>
          {:else}
            <div class="cards">
              {#each JA_NEIN.includes(frage.code) ? ['ja', 'nein'] : OPT[frage.code] as o (o)}
                {@const text = JA_NEIN.includes(frage.code) ? L(`es.lage.${o}`) : L(`es.lage.${frage.code}.${o}`)}
                {@const zeile = `es.lage.${frage.code}.${o}.l`}
                <button type="button" class="card-btn" onclick={() => antworten(frage!, JA_NEIN.includes(frage!.code) ? o === 'ja' : o)}>
                  <span><span class="card-title">{text}</span>{#if zeile in ZEILEN}<span class="quiet">{L(zeile)}</span>{/if}</span>
                  <Icon name="right" />
                </button>
              {/each}
            </div>
          {/if}
        </div>
      {/key}
    {:else if plan}
      <p class="small">{t('es.lage.fertig')}</p>
    {/if}

    {#if plan}
      <div class="plan" data-testid="plan">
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
  /* as the prototype's interview: question, answer, "Ändern" in one row; on a phone the question above */
  .transcript li {
    display: grid;
    grid-template-columns: minmax(0, 1fr) minmax(0, 1fr) auto;
    gap: 0 var(--s4);
    align-items: baseline;
  }
  @media (max-width: 640px) {
    .transcript li {
      grid-template-columns: 1fr auto;
    }
    .transcript li > .quiet {
      grid-column: 1 / -1;
    }
  }
  .mehr {
    grid-column: 1 / -1;
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(14rem, 1fr));
    gap: 0.5rem 0.75rem;
    padding: 0.25rem 0 0.5rem 0.75rem;
    border-left: 2px solid var(--line, currentColor);
  }
  .mehr:not(:has(*)) {
    display: none;
  }
  .eintrag {
    display: grid;
    gap: 0.5rem;
    grid-column: 1 / -1;
    grid-template-columns: repeat(auto-fit, minmax(14rem, 1fr));
  }
  .kopf {
    grid-column: 1 / -1;
    margin: 0;
    display: flex;
    gap: 0.75rem;
    align-items: baseline;
  }
  .marks {
    display: flex;
    flex-wrap: wrap;
    gap: 0.25rem 0.75rem;
  }
  .frage {
    display: grid;
    gap: 0.5rem;
    margin-top: 0.75rem;
  }
  .frage h3:focus {
    outline: none;
  }
  .mehr-wahl {
    cursor: pointer;
  }
  .mehr-wahl.on {
    border-color: var(--accent);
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
