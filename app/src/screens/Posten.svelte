<script lang="ts">
  // One Offener Posten: its Buchung, Belege and payments, and "Zahlung erfassen" by hand (date,
  // amount, way), also for further open Posten of the same kind in one payment. This is the whole
  // manual way: no bank file is needed. An open Forderung can be written off (Forderungsausfall)
  // behind the confirmation dialog.
  import { command, query, type Warnung } from '../lib/api'
  import { zaehlen } from '../lib/app.svelte'
  import { t, datum } from '../lib/i18n.svelte'
  import { href } from '../lib/router.svelte'
  import { toast } from '../lib/toast.svelte'
  import { cent, dezimal, eingabe, geld } from '../lib/buch'
  import { heute } from '../lib/mandant'
  import { liste } from '../lib/liste'
  import type { Bankkonto, Posten } from '../lib/bank'
  import type { Key } from '../lib/strings'
  import Sheet from '../lib/Sheet.svelte'
  import Refusal from '../lib/Refusal.svelte'
  import Warnungen from '../lib/Warnungen.svelte'
  import Forderungsausfall from '../lib/Forderungsausfall.svelte'

  let { postenId, close, trail }: { postenId: string; close: string; trail: [string, string][] } = $props()

  let p = $state<Posten | null>(null)
  let error = $state<unknown>(null)
  let warnungen = $state<Warnung[]>([])
  let konten = $state<Bankkonto[]>([])
  let weitere = $state<Posten[]>([])
  let mit = $state<string[]>([])
  const f = $state({ datum: heute(), betrag: '', weg: 'bank' as 'bank' | 'bar' | 'privat_ausgelegt', konto: '' })
  let erfassen = $state(false)
  let ausfall = $state(false)
  const ausgebucht = $derived((p as unknown as { ausfall?: { buchung_id: string; datum: string; betrag: string } | null } | null)?.ausfall ?? null)
  let busy = $state(false)

  async function laden() {
    try {
      p = await query('open_item.get', { open_item_id: postenId })
      f.betrag = eingabe(Math.abs(cent(String(p.remainder)) ?? 0))
    } catch (e) {
      error = e
    }
  }
  laden()
  query('bank_account.list', {}).then((r) => ((konten = r.bank_accounts.filter((k) => !k.closed_on)), (f.konto = konten[0]?.bank_account_id ?? '')), () => {})
  function oeffnen() {
    erfassen = true
    if (p) liste<Posten>('open_item.list', { filter: { kind: p.kind, state: 'offen' }, sort: 'date', seite: 1, pro: 500 }).then((r) => (weitere = r.rows.filter((x) => x.open_item_id !== postenId)), () => {})
  }

  async function zahlen(e: SubmitEvent) {
    e.preventDefault()
    busy = true
    error = null
    warnungen = []
    try {
      const c = cent(f.betrag)
      const r = await command(
        'payment.record',
        {
          posten: [{ open_item_id: postenId, amount: c === null ? undefined : dezimal(c) }, ...mit.map((id) => ({ open_item_id: id }))],
          date: f.datum,
          weg: f.weg,
          bank_account_id: f.weg === 'bank' && f.konto ? f.konto : undefined,
        },
        { idempotencyKey: crypto.randomUUID() },
      )
      toast(t('op.gezahlt'))
      zaehlen()
      erfassen = false
      mit = []
      await laden()
      warnungen = r.warnings ?? []
    } catch (err) {
      error = err
    } finally {
      busy = false
    }
  }
  const WEGE = $derived((p?.kind !== 'verbindlichkeit' ? ['bank', 'bar'] : ['bank', 'bar', 'privat_ausgelegt']) as ('bank' | 'bar' | 'privat_ausgelegt')[])
</script>

<Sheet title={p?.text ?? t('op.titel')} sub={p ? `${t(p.kind === 'forderung' ? 'op.forderung' : p.kind === 'anzahlung' ? 'op.anzahlung' : 'op.verbindlichkeit')} · ${t(`op.zustand.${p.state}` as Key)}` : undefined} {close} {trail}>
  {#if p}
    <dl class="facts eins">
      <div class="fact"><dt>{t('op.betrag')}</dt><dd class="betrag">{geld(p.amount)}</dd></div>
      <div class="fact"><dt>{t('op.gezahlt.label')}</dt><dd class="betrag">{geld(p.paid)}</dd></div>
      <div class="fact"><dt>{t('op.rest')}</dt><dd class="betrag" data-testid="rest">{geld(p.remainder)}</dd></div>
      <div class="fact"><dt>{t('op.datum')}</dt><dd>{datum(p.date)}{p.leistungsdatum && p.leistungsdatum !== p.date ? ` · ${t('beleg.feld.leistungsdatum')} ${datum(p.leistungsdatum)}` : ''}</dd></div>
      {#if ausgebucht}<div class="fact"><dt>{t('opd.aus')}</dt><dd><a href={href(`/auswertungen/journal/${ausgebucht.buchung_id}`)} data-testid="ausfall">{geld(ausgebucht.betrag)} · {datum(ausgebucht.datum)}</a></dd></div>{/if}
      <div class="fact"><dt>{t('op.alter')}</dt><dd>{t('op.tage', { n: p.alter_tage })}</dd></div>
      <!-- An Anzahlungsrechnung has no Buchung: the Posten is the Rechnung itself. -->
      {#if p.kind === 'anzahlung'}<div class="fact"><dt>{t('re.art.anzahlung')}</dt><dd><a href={href(`/einnahmen/rechnungen/${p.open_item_id}`)}>{p.rechnungsnummer}</a></dd></div>
      {:else}<div class="fact"><dt>{t('op.buchung')}</dt><dd><a href={href(`/auswertungen/journal/${p.buchung_id}`)}>{t('abgleich.buchung', { nr: p.number })}</a></dd></div>{/if}
      {#if p.beleg_ids.length}<div class="fact"><dt>{t('nav.belege')}</dt><dd>{#each p.beleg_ids as b, i (b)}<a href={href(`/belege/alle/${b}`)}>{p.rechnungsnummer && i === 0 ? p.rechnungsnummer : t('op.beleg_ansehen')}</a> {/each}</dd></div>{/if}
    </dl>

    <h3>{t('op.zahlungen')}</h3>
    <ul class="rows">
      {#each p.payments as z (z.payment_id)}
        <li class="row static zahl" class:storno={z.storniert}>
          <span>{datum(z.date)} · {t(`op.weg.${z.weg}` as Key)}{z.storniert ? ` · ${t('op.storniert')}` : ''}</span>
          <span><a href={href(`/auswertungen/journal/${z.buchung_id}`)}>{t('abgleich.buchung', { nr: z.number })}</a>{#each z.bank_transaction_ids as u (u)} · <a href={href(`/ausgaben/zahlungen/${u}`)}>{t('abgleich.bankumsatz')}</a>{/each}</span>
          <span class="betrag">{geld(z.amount)}</span>
        </li>
      {:else}
        <li class="quiet">{t('op.keine_zahlung')}</li>
      {/each}
    </ul>

    {#if erfassen}
      <form id="zahlung" onsubmit={zahlen}>
        <h3>{t('op.erfassen')}</h3>
        <div class="satz zwei">
          <label class="field"><span>{t('op.zahl_datum')}</span><input type="date" bind:value={f.datum} required /></label>
          <label class="field"><span>{t('op.zahl_betrag')}</span><input inputmode="decimal" bind:value={f.betrag} required /></label>
        </div>
        <label class="field">
          <span>{t('op.weg')}</span>
          <select bind:value={f.weg}>{#each WEGE as w (w)}<option value={w}>{t(`op.weg.${w}` as Key)}</option>{/each}</select>
        </label>
        {#if f.weg === 'bank' && konten.length > 1}
          <label class="field"><span>{t('zahlungen.bankkonto')}</span><select bind:value={f.konto}>{#each konten as k (k.bank_account_id)}<option value={k.bank_account_id}>{k.name}</option>{/each}</select></label>
        {/if}
        {#if weitere.length}
          <fieldset>
            <legend>{t('op.weitere')}</legend>
            {#each weitere as w (w.open_item_id)}
              <label class="check"><input type="checkbox" value={w.open_item_id} bind:group={mit} /><span>{w.text} · {datum(w.date)} · <span class="betrag">{geld(w.remainder)}</span></span></label>
            {/each}
          </fieldset>
        {/if}
      </form>
    {/if}
    {#if p.kind === 'forderung' && p.state === 'offen' && !erfassen}
      <section class="note" data-testid="ausfall">
        <p><strong>{t('opd.aus')}</strong>: {t('opd.aus.when')}</p>
        <p class="small quiet">{t('opd.aus.tip')}</p>
        <div><button type="button" class="btn" onclick={() => (ausfall = true)}>{t('opd.aus.do')}</button></div>
      </section>
      <Forderungsausfall bind:open={ausfall} postenId={postenId} betrag={p.remainder} ondone={() => (zaehlen(), laden())} />
    {/if}
    <Warnungen {warnungen} />
    <Refusal {error} />
  {:else}
    <Refusal {error} />
  {/if}
  {#snippet foot()}
    {#if p && erfassen}
      <button type="button" class="btn" onclick={() => (erfassen = false)}>{t('aktion.abbrechen')}</button>
      <button type="submit" form="zahlung" class="btn primary" disabled={busy}>{t('op.erfassen.aktion')}</button>
    {:else if p && p.state === 'offen'}
      <button type="button" class="btn primary" onclick={oeffnen}>{t('op.erfassen')}</button>
    {/if}
  {/snippet}
</Sheet>

<style>
  .eins {
    grid-template-columns: minmax(0, 1fr);
  }
  .zahl {
    grid-template-columns: minmax(0, 1fr) auto auto;
  }
</style>
