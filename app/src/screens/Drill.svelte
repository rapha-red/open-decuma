<script lang="ts">
  import Glosse from '../lib/Glosse.svelte'
  // The drill-down of the Auswertungen, the way an auditor reads the books: the rest of the route
  // behind `/auswertungen/<tab>/` is the chain. A Konto (its number) opens its sheet for the period,
  // `bu-<nr>` a Buchung of it, `beleg` (or `beleg-<id>`) the Beleg of that Buchung; `ks-<id>` names
  // the Kostenstelle a Konto was opened from. The last segment is the sheet shown, the breadcrumbs
  // lead back up, closing returns to the report with its period.
  import { query, Problem, type Schemas } from '../lib/api'
  import { app } from '../lib/app.svelte'
  import { t, datum } from '../lib/i18n.svelte'
  import { route, href } from '../lib/router.svelte'
  import { geld } from '../lib/buch'
  import { abfrage } from '../lib/zeitraum.svelte'
  import Sheet from '../lib/Sheet.svelte'
  import Refusal from '../lib/Refusal.svelte'
  import Buchung from './Buchung.svelte'
  import Vorgang from './Vorgang.svelte'

  let { base, titel, chain }: { base: string; titel: string; chain: string[] } = $props()

  const q = $derived(route.query)
  const zu = (i: number) => href(`${base}/${chain.slice(0, i + 1).join('/')}`, q)
  const close = $derived(href(base, q))
  const last = $derived(chain.at(-1) ?? '')
  const istKonto = (x: string) => /^\d+$/.test(x)
  /** The Konto the chain last passed: its sheet resolves the number of a Buchung to its id. */
  const konto = $derived([...chain].reverse().find(istKonto))
  const buNr = $derived(Number([...chain].reverse().find((x) => x.startsWith('bu-'))?.slice(3)) || null)

  let blatt = $state<Schemas['Blatt'] | null>(null)
  let buchung = $state<Schemas['Buchung'] | null>(null)
  let error = $state<unknown>(null)
  $effect(() => {
    if (!konto) return
    const p = abfrage()
    query('konto.ledger_sheet', { konto, von: p.von, bis: p.bis }).then((b) => (blatt = b), (e) => (error = e))
  })
  const buchungId = $derived(buNr && blatt ? blatt.rows.find((z) => z.number === buNr)?.buchung_id : undefined)
  $effect(() => {
    if (buchungId && !istKonto(last) && !last.startsWith('bu-')) query('buchung.get', { buchung_id: buchungId }).then((b) => (buchung = b), (e) => (error = e))
  })
  const belegId = $derived(last.startsWith('beleg-') ? last.slice(6) : last === 'beleg' ? buchung?.belege[0]?.beleg_id : undefined)

  /** Breadcrumbs: the report, then every step of the chain before the last. */
  const label = (x: string) => (istKonto(x) ? (blatt && x === konto ? `${app.profi ? x + ' ' : ''}${blatt.konto.name}` : x) : x.startsWith('bu-') ? t('buchung.nummer', { n: x.slice(3) }) : x.startsWith('beleg') ? t('dr.beleg') : '')
  const trail = $derived<[string, string][]>([[titel, close], ...chain.slice(0, -1).flatMap((x, i): [string, string][] => (label(x) ? [[label(x), zu(i)]] : []))])
  const here = $derived(zu(chain.length - 1).slice(1).split('?')[0])
</script>

{#if istKonto(last)}
  <Sheet title={blatt ? label(last) : last} sub={blatt ? `${blatt.konto.position_bezeichnung ?? ''}` : undefined} {close} {trail} wide>
    <Refusal {error} />
    {#if blatt}
      <table class="zeilen" aria-label={t('kontoblatt.label')}>
        <thead>
          <tr>
            <th scope="col">{t('journal.datum')}</th>
            <th scope="col">{t('journal.nr')}</th>
            <th scope="col">{t('journal.text')}</th>
            <th scope="col" class="betrag"><Glosse text={t('journal.soll')} /></th>
            <th scope="col" class="betrag"><Glosse text={t('journal.haben')} /></th>
            <th scope="col" class="betrag">{t('kontenplan.saldo')}</th>
          </tr>
        </thead>
        <tbody>
          <tr class="unterzeile"><td colspan="5">{t('kontoblatt.anfang')}</td><td class="betrag">{geld(blatt.opening_balance)}</td></tr>
          {#each blatt.rows as z, i (i)}
            <tr>
              <td>{datum(z.date)}</td>
              <td class="mono">{z.number ?? ''}</td>
              <td>{#if z.number}<a href={href(`${here}/bu-${z.number}`, q)}>{z.text}</a>{:else}{z.text}{/if}</td>
              <td class="betrag">{Number(z.soll) ? geld(z.soll) : ''}</td>
              <td class="betrag">{Number(z.haben) ? geld(z.haben) : ''}</td>
              <td class="betrag">{geld(z.saldo)}</td>
            </tr>
          {:else}
            <tr><td colspan="6" class="quiet">{t('dr.k.none')}</td></tr>
          {/each}
        </tbody>
        <tfoot><tr class="summe"><td colspan="5">{t('kontoblatt.ende')}</td><td class="betrag" data-testid="endsaldo">{geld(blatt.closing_balance)}</td></tr></tfoot>
      </table>
    {/if}
  </Sheet>
{:else if last.startsWith('bu-')}
  {#if buchungId}
    {#key buchungId}
      <Buchung
        {buchungId}
        {close}
        {trail}
        kontoHref={(k) => href(`${base}/${k}`, q)}
        belegHref={(id, i) => href(`${here}/${i ? 'beleg-' + id : 'beleg'}`, q)}
      />
    {/key}
  {:else if blatt}
    <Refusal error={new Problem({ code: 'not_found', detail: t('dr.b.none') })} />
  {/if}
{:else if belegId}
  {#key belegId}<Vorgang {belegId} {close} {trail} />{/key}
{/if}
