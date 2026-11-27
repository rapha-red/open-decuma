<script lang="ts">
  // The Einkommensteuerbescheid (#203): recorded by hand, compared line by line with the transmitted
  // Erklärung. Simple first: one sentence, the own differences as Hinweise with line and amount, the
  // Einspruchsfrist and one next step; every line and those only the Bescheid states one step away.
  // Whether to object stays the person's decision. Routes: #/privat/est/bescheid, /bescheid/:id.
  import { command, query, type Schemas } from '../lib/api'
  import { t, datum } from '../lib/i18n.svelte'
  import { seg } from '../lib/router.svelte'
  import { toast } from '../lib/toast.svelte'
  import { geld } from '../lib/buch'
  import { heute } from '../lib/mandant'
  import type { Key } from '../lib/strings'
  import Refusal from '../lib/Refusal.svelte'
  import Naechster from '../lib/Naechster.svelte'
  import Crumbs from '../lib/Crumbs.svelte'
  import { JAHR } from '../lib/est.svelte'

  type Bescheid = Schemas['Bescheid']
  type Zeile = Schemas['EstBescheidZeile']
  const s = $derived(seg())
  const id = $derived(s[3] ?? '')
  const jahr = JAHR
  let error = $state<unknown>(null)
  let busy = $state(false)
  let neu = $state(0)
  let bescheide = $state<Bescheid[]>([])
  let zeilen = $state<Zeile[]>([])
  $effect(() => {
    void neu
    query('bescheid.list', {}).then((r) => (bescheide = r.filter((b) => b.steuerart === 'einkommensteuer')), (e) => (error = e))
  })
  query('est.bescheid_lines', { year: jahr }).then((r) => (zeilen = r), () => {})
  // A Bescheid missing from a list loaded before (just recorded elsewhere): read on its own.
  let einzeln = $state<Bescheid | null>(null)
  $effect(() => {
    void neu
    if (id && !bescheide.some((b) => b.id === id)) query('bescheid.get', { id }).then((b) => (einzeln = b), () => (einzeln = null))
  })
  const bescheid = $derived(bescheide.find((b) => b.id === id) ?? (einzeln?.id === id ? einzeln : undefined))

  // The lines most Bescheide state, in the simple form; every other line under "Weitere Zeilen".
  const EINFACH = ['zu_versteuerndes_einkommen', 'festzusetzende_einkommensteuer', 'solidaritaetszuschlag', 'kirchensteuer', 'anzurechnende_lohnsteuer', 'abrechnung_einkommensteuer']
  // Two columns per person when the Erklärung was a Zusammenveranlagung (the person can still change it).
  let zwei = $state(false)
  query('tax_return.get', { year: jahr }).then((e) => (zwei = e.selected === 'zusammenveranlagung'), () => {})
  const felder = $derived(
    zeilen.flatMap((z) =>
      z.per_person && zwei
        ? [{ key: `${z.key}_person_a`, name: `${z.name} Person A`, base: z.key }, { key: `${z.key}_person_b`, name: `${z.name} Person B`, base: z.key }]
        : [{ key: z.key, name: z.name, base: z.key }],
    ),
  )
  let form = $state({ datum: heute(), weg: 'post' as 'post' | 'elektronisch' | 'datenabruf', art: 'jahresbescheid' })
  let werte = $state<Record<string, string>>({})
  let auf = $state(false)

  async function tun(f: () => Promise<unknown>, ok?: string) {
    busy = true
    error = null
    try {
      await f()
      if (ok) toast(ok)
      neu++
    } catch (e) {
      error = e
    } finally {
      busy = false
    }
  }
  const erfassen = (ev: SubmitEvent) => {
    ev.preventDefault()
    const rows = Object.fromEntries(Object.entries(werte).filter(([, v]) => v.trim() !== '').map(([k, v]) => [k, v.trim().replace(/\./g, '').replace(',', '.')]))
    tun(async () => {
      const b = await command('est.record_bescheid', { year: jahr, kind: form.art, date: form.datum, bekanntgabeweg: form.weg, angaben: { rows } })
      auf = false
      werte = {}
      location.hash = `#/privat/est/bescheid/${b.id}`
    }, t('toast.gespeichert'))
  }
  const eigene = $derived(bescheid?.deviations.filter((z) => !z.folgt_aus.length) ?? [])
</script>

{#snippet feld(f: { key: string; name: string })}
  <label class="field"><span>{f.name}</span><input inputmode="decimal" bind:value={werte[f.key]} data-key={f.key} /></label>
{/snippet}

<section class="page">
  <Crumbs trail={[[t('nav.startseite'), '#/startseite'], [t('es.ergebnis.crumb'), '#/privat/est/ergebnis']]} current={t('eb2.crumb')} />
  <div class="page-head"><h1>{t('eb2.titel')} {jahr}</h1></div>
  <Refusal {error} />

  {#if id && bescheid}
    {@const b = bescheid}
    {#if !b.bestaetigt}<Naechster text={b.next_step} />{/if}
    {#if b.einspruchsfrist}
      <p>{t('vw.kette', { a: datum(b.einspruchsfrist.aufgabe), b: datum(b.einspruchsfrist.bekanntgabe), c: datum(b.einspruchsfrist.fristende) })}</p>
    {/if}
    {#if b.verglichen.length}
      <p class="hauptsatz" data-testid="satz">{b.deviations.length ? t('eb2.abweichend', { n: b.deviations.length, m: b.deviations.length - eigene.length }) : t('eb2.gleich')}</p>
      {#if eigene.length}
        <h2 class="label">{t('eb2.eigene')}</h2>
        <ul class="plain liste" data-testid="eigene">
          {#each eigene as z (z.schluessel)}<li><span>{t('eb2.hinweis', { zeile: z.name, betrag: geld(z.deviation) })}</span></li>{/each}
        </ul>
      {/if}
      <details class="block">
        <summary>{t('eb2.details')}</summary>
        <div class="table">
          <table aria-label={t('eb2.details')}>
            <thead><tr><th scope="col"></th><th scope="col" class="num">{t('vw.erklaert')}</th><th scope="col" class="num">{t('vw.bescheid')}</th><th scope="col" class="num">{t('vw.abweichung')}</th></tr></thead>
            <tbody>
              {#each b.verglichen as z (z.schluessel)}
                <tr><td class="first">{z.name}{#if z.folgt_aus.length}<br /><span class="quiet">{t('vw.v2.folgt', { z: z.folgt_aus.join(', ') })}</span>{/if}</td><td class="num" data-label={t('vw.erklaert')}>{geld(z.erklaert)}</td><td class="num" data-label={t('vw.bescheid')}>{geld(z.bescheid)}</td><td class="num" data-label={t('vw.abweichung')}>{Number(z.deviation) ? geld(z.deviation) : '–'}</td></tr>
              {/each}
            </tbody>
          </table>
        </div>
        {#if b.shown_only.length}
          <p class="small quiet">{t('eb2.nur_bescheid')}</p>
          <ul class="plain liste">{#each b.shown_only as z (z.name)}<li><span>{z.name}</span><span class="num">{geld(z.bescheid)}</span></li>{/each}</ul>
        {/if}
      </details>
    {/if}
    {#if b.payments.length}
      <h2 class="label">{t('eb2.zahlungen')}</h2>
      <ul class="plain liste">{#each b.payments as z (z.name + z.due)}<li><span>{z.name}</span><span>{geld(z.amount)}{#if z.due}{' · '}{datum(z.due)}{/if}</span></li>{/each}</ul>
    {/if}
    <details class="block"><summary>{t('vw.wege')}</summary><ul>{#each b.wege as w}<li>{w}</li>{/each}</ul><p class="quiet">{t('vw.wege.fall')}</p></details>
    <p class="actions left">
      {#if !b.bestaetigt && !b.einspruch_id}<button class="btn primary" disabled={busy} onclick={() => tun(() => command('est.confirm_bescheid', { id: b.id }), t('toast.gespeichert'))}>{t('vw.passt')}</button>{/if}
      {#if !b.einspruch_id}<button class="btn" disabled={busy} onclick={() => tun(() => command('est.prepare_einspruch', { bescheid_id: b.id }), t('vw.einspruch.da'))}>{t('vw.einspruch')}</button>{/if}
    </p>
  {:else if !id}
    <p>{t('eb2.link.text')}</p>
    <p><button type="button" class="btn primary" aria-expanded={auf} onclick={() => (auf = !auf)}>{t('eb2.erfassen')}</button></p>
    {#if auf}
      <form class="inline-form block" onsubmit={erfassen}>
        <label class="field"><span>{t('eb2.datum')}</span><input type="date" bind:value={form.datum} required /></label>
        <label class="field"><span>{t('eb2.weg')}</span>
          <select bind:value={form.weg}>{#each ['post', 'elektronisch', 'datenabruf'] as x}<option value={x}>{t(`vw.weg.${x}` as Key)}</option>{/each}</select>
        </label>
        <label class="field"><span>{t('eb2.art')}</span>
          <select bind:value={form.art}>{#each ['jahresbescheid', 'geaendert'] as x}<option value={x}>{t(`vw.art.${x}` as Key)}</option>{/each}</select>
        </label>
        <fieldset class="block">
          <legend>{t('eb2.zeilen')}</legend>
          <p class="small quiet">{t('eb2.zeilen.tip')}</p>
          <label class="check"><input type="checkbox" bind:checked={zwei} /> {t('es.art.zusammenveranlagung')}</label>
          {#each felder.filter((f) => EINFACH.includes(f.base)) as f (f.key)}{@render feld(f)}{/each}
          <details><summary>{t('eb2.weitere')}</summary>{#each felder.filter((f) => !EINFACH.includes(f.base)) as f (f.key)}{@render feld(f)}{/each}</details>
        </fieldset>
        <button class="btn primary" disabled={busy}>{t('aktion.speichern')}</button>
      </form>
    {/if}
    {#if bescheide.length}
      <ul class="rows">
        {#each bescheide as b (b.id)}
          <li data-testid="bescheid-{b.id}">
            <div class="was">
              <a class="strong" href={`#/privat/est/bescheid/${b.id}`}>{b.year} · {t(`vw.art.${b.kind}` as Key)}</a>
              <p class="quiet">{datum(b.date)}{#if b.frist_bis && !b.bestaetigt}{' · '}{t('vw.frist', { tag: datum(b.frist_bis) })}{/if}</p>
            </div>
            <span class="status" class:an={b.bestaetigt}>{b.bestaetigt ? t('vw.bestaetigt') : t('eb2.offen')}</span>
          </li>
        {/each}
      </ul>
    {:else}
      <p class="quiet">{t('eb2.leer')}</p>
    {/if}
  {/if}
</section>

<style>
  .hauptsatz {
    margin: var(--s4) 0 var(--s2);
    font-size: var(--fs-lg);
    font-weight: var(--fw-semibold);
  }
  .block {
    margin-top: var(--s4);
  }
  .label {
    font-size: var(--fs-md);
    margin: var(--s4) 0 var(--s2);
  }
  .plain {
    list-style: none;
    margin: 0;
    padding: 0;
  }
  .liste li {
    display: flex;
    flex-wrap: wrap;
    gap: var(--s2) var(--s4);
    justify-content: space-between;
    padding: var(--s2) 0;
    border-bottom: var(--hairline);
  }
  /* the app's phone table drops the header row: name each amount */
  @media (max-width: 760px) {
    td.num[data-label]::before {
      content: attr(data-label) ' ';
    }
  }
  fieldset {
    border: 0;
    padding: 0;
    min-width: 0;
  }
</style>
