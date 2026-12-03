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
  import Bankzugaenge from '../lib/Bankzugaenge.svelte'

  let { konto, close }: { konto: string; close: string } = $props()
  let blatt = $state<Schemas['Blatt'] | null>(null)
  let error = $state<unknown>(null)
  const laden = () => query('konto.ledger_sheet', { konto }).then((b) => (blatt = b), (e) => (error = e))
  laden()
  // The Konto of a Bankkonto shows its Bankzugang, or "Bank verbinden" (#42).
  let bankkonten = $state<string[]>([])
  query('bank_account.list', {}).then((r) => (bankkonten = r.bank_accounts.filter((k) => k.konto === konto && !k.closed_on).map((k) => k.bank_account_id)), () => {})
</script>

<Sheet title={blatt ? `${app.profi ? konto + ' ' : ''}${blatt.konto.name}` : konto} sub={t('kontoblatt.sub')} {close} trail={[[t('auswertungen.kontenplan'), close]]} wide>
  <Refusal {error} />
  {#if bankkonten.length}<Bankzugaenge kompakt konten={bankkonten} />{/if}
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
        <tr class="unterzeile"><td colspan="5">{t('kontoblatt.anfang')}</td><td class="betrag">{geld(blatt.opening_balance)}</td></tr>
        {#each blatt.rows as z, i (i)}
          <tr>
            <td class="mono">{z.number ?? ''}</td>
            <td>{datum(z.date)}</td>
            <td>{#if z.buchung_id}<a href={dorthin(`/auswertungen/journal/${z.buchung_id}`)}>{z.text}</a>{:else}{z.text}{/if}</td>
            <td class="betrag">{z.soll ? geld(z.soll) : ''}</td>
            <td class="betrag">{z.haben ? geld(z.haben) : ''}</td>
            <td class="betrag">{geld(z.saldo)}</td>
          </tr>
        {/each}
      </tbody>
      <tfoot><tr class="summe"><td colspan="5">{t('kontoblatt.ende')}</td><td class="betrag" data-testid="endsaldo">{geld(blatt.closing_balance)}</td></tr></tfoot>
    </table>
  {/if}
</Sheet>
