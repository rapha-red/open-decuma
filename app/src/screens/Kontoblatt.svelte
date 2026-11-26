<script lang="ts">
  import Glosse from '../lib/Glosse.svelte'
  // The account sheet of a Konto: opening balance, every Buchungszeile with the running balance,
  // closing balance; a line leads to its Buchung and on to the Beleg, and back here.
  import { query, type Schemas } from '../lib/api'
  import { app } from '../lib/app.svelte'
  import { t, datum } from '../lib/i18n.svelte'
  import { geld, dorthin } from '../lib/buch'
  import Sheet from '../lib/Sheet.svelte'
  import Refusal from '../lib/Refusal.svelte'

  let { konto, close }: { konto: string; close: string } = $props()
  let blatt = $state<Schemas['Blatt'] | null>(null)
  let error = $state<unknown>(null)
  const laden = () => query('konto.ledger_sheet', { konto }).then((b) => (blatt = b), (e) => (error = e))
  laden()
</script>

<Sheet title={blatt ? `${app.profi ? konto + ' ' : ''}${blatt.konto.bezeichnung}` : konto} sub={t('kontoblatt.sub')} {close} trail={[[t('auswertungen.kontenplan'), close]]} wide>
  <Refusal {error} />
  {#if blatt}
    <table class="zeilen" aria-label={t('kontoblatt.label')}>
      <thead>
        <tr>
          <th scope="col">{t('journal.nr')}</th>
          <th scope="col">{t('journal.datum')}</th>
          <th scope="col">{t('journal.text')}</th>
          <th scope="col" class="betrag"><Glosse text={t('journal.soll')} /></th>
          <th scope="col" class="betrag"><Glosse text={t('journal.haben')} /></th>
          <th scope="col" class="betrag">{t('kontenplan.saldo')}</th>
        </tr>
      </thead>
      <tbody>
        <tr class="unterzeile"><td colspan="5">{t('kontoblatt.anfang')}</td><td class="betrag">{geld(blatt.anfangssaldo)}</td></tr>
        {#each blatt.zeilen as z, i (i)}
          <tr>
            <td class="mono">{z.nummer}</td>
            <td>{datum(z.datum)}</td>
            <td><a href={dorthin(`/auswertungen/journal/${z.buchung_id}`)}>{z.text}</a></td>
            <td class="betrag">{z.soll ? geld(z.soll) : ''}</td>
            <td class="betrag">{z.haben ? geld(z.haben) : ''}</td>
            <td class="betrag">{geld(z.saldo)}</td>
          </tr>
        {/each}
      </tbody>
      <tfoot><tr class="summe"><td colspan="5">{t('kontoblatt.ende')}</td><td class="betrag" data-testid="endsaldo">{geld(blatt.endsaldo)}</td></tr></tfoot>
    </table>
  {/if}
</Sheet>
