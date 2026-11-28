<script lang="ts">
  // The home-office days of one Person and year for both sides of the Tagespauschale (#231): one
  // statement read by the Anlage N and the Einnahmenüberschussrechnung (home_office.set_days).
  import { t, lang } from './i18n.svelte'
  import { geld } from './buch'
  import { command, query } from './api'
  import Refusal from './Refusal.svelte'
  import type { Key } from './strings'

  // klappbar: folded under its title, and shown only to a Person with a Betrieb (an employee alone
  // states the home-office days of the Anlage N in its own field).
  // ongesetzt: whether the days are stored; the screen then hides an older field for the same days.
  let { person, jahr, onsaved, klappbar = false, ongesetzt }: { person: string; jahr: number; onsaved?: () => void; klappbar?: boolean; ongesetzt?: (gesetzt: boolean) => void } = $props()
  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  let r = $state<any>(null)
  let f = $state({ only_employment: '', only_business: '', shared: '', business: '', employment: '', cut: '' })
  let error = $state<unknown>(null)
  let busy = $state(false)
  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  function zeigen(x: any) {
    r = x
    const i = x?.input
    ongesetzt?.(!!i)
    if (i) f = { only_employment: String(i.only_employment), only_business: String(i.only_business), shared: String(i.shared), business: i.assigned ? String(i.assigned[0]) : '', employment: i.assigned ? String(i.assigned[1]) : '', cut: i.cut ?? '' }
  }
  $effect(() => {
    query('home_office.get_days' as never, { person_id: person, year: jahr } as never).then(zeigen, (e) => (error = e))
  })
  const n = (s: string) => Number(s || 0)
  async function speichern(e: SubmitEvent) {
    e.preventDefault()
    busy = true
    error = null
    try {
      const mit = f.business !== '' || f.employment !== ''
      zeigen(
        await command('home_office.set_days' as never, {
          person_id: person,
          year: jahr,
          only_employment: n(f.only_employment),
          only_business: n(f.only_business),
          shared: n(f.shared),
          assigned: mit ? { business: n(f.business), employment: n(f.employment) } : null,
          cut: f.cut || null,
          reason: t('ho.grund'),
        } as never),
      )
      onsaved?.()
    } catch (err) {
      error = err
    } finally {
      busy = false
    }
  }
  const fragen = $derived((r?.result?.questions ?? []) as { text: string; text_en: string }[])
</script>

{#snippet inhalt()}
  <form class="felder ho" data-testid="home-office-days" onsubmit={speichern}>
    <p class="small quiet">{t('ho.text')}</p>
    {#each [['only_employment', 'ho.nur_anstellung'], ['only_business', 'ho.nur_betrieb'], ['shared', 'ho.beide'], ['business', 'ho.davon_betrieb'], ['employment', 'ho.davon_anstellung']] as [k, l] (k)}
      <label class="field"><span>{t(l as Key)}</span><input class="mono" inputmode="numeric" autocomplete="off" bind:value={f[k as keyof typeof f]} /></label>
    {/each}
    <label class="field"
      ><span>{t('ho.kuerzen')}</span>
      <select bind:value={f.cut}>{#each ['', 'employment', 'business'] as c (c)}<option value={c}>{t(`ho.kuerzen.${c || 'keine'}` as Key)}</option>{/each}</select>
    </label>
    <button class="btn" disabled={busy}>{t('aktion.speichern')}</button>
  </form>
  <Refusal {error} />
  {#each fragen as q (q.text)}<p class="note attn" data-testid="ho-frage">{lang() === 'de' ? q.text : q.text_en}</p>{/each}
  {#if r?.result && !fragen.length}
    <p class="small" data-testid="ho-ergebnis">{t('ho.ergebnis', { n: r.result.days_anlage_n, nb: geld(r.result.anlage_n ?? '0'), e: r.result.days_euer, eb: geld(r.result.euer ?? '0') })}</p>
  {/if}
{/snippet}

{#if !klappbar}
  {@render inhalt()}
{:else if r?.has_betrieb}
  <details class="ho-tage"><summary class="small">{t('ho.titel')}</summary>{@render inhalt()}</details>
{/if}
