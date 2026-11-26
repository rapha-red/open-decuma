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
      p = await query('offener_posten.lesen', { posten_id: postenId })
      f.betrag = eingabe(Math.abs(cent(String(p.rest)) ?? 0))
    } catch (e) {
      error = e
    }
  }
  laden()
  query('bankkonto.liste', {}).then((r) => ((konten = r.bankkonten.filter((k) => !k.geschlossen_am)), (f.konto = konten[0]?.bankkonto_id ?? '')), () => {})
  function oeffnen() {
    erfassen = true
    if (p) liste<Posten>('offene_posten.liste', { filter: { art: p.art, zustand: 'offen' }, sort: 'datum', seite: 1, pro: 500 }).then((r) => (weitere = r.rows.filter((x) => x.posten_id !== postenId)), () => {})
  }

  async function zahlen(e: SubmitEvent) {
    e.preventDefault()
    busy = true
    error = null
    warnungen = []
    try {
      const c = cent(f.betrag)
      const r = await command(
        'zahlung.erfassen',
        {
          posten: [{ posten_id: postenId, betrag: c === null ? undefined : dezimal(c) }, ...mit.map((id) => ({ posten_id: id }))],
          datum: f.datum,
          weg: f.weg,
          bankkonto_id: f.weg === 'bank' && f.konto ? f.konto : undefined,
        },
        { idempotencyKey: crypto.randomUUID() },
      )
      toast(t('op.gezahlt'))
      zaehlen()
      erfassen = false
      mit = []
      await laden()
      warnungen = r.warnungen ?? []
    } catch (err) {
      error = err
    } finally {
      busy = false
    }
  }
  const WEGE = $derived((p?.art !== 'verbindlichkeit' ? ['bank', 'bar'] : ['bank', 'bar', 'privat_ausgelegt']) as ('bank' | 'bar' | 'privat_ausgelegt')[])
</script>

<Sheet title={p?.text ?? t('op.titel')} sub={p ? `${t(p.art === 'forderung' ? 'op.forderung' : p.art === 'anzahlung' ? 'op.anzahlung' : 'op.verbindlichkeit')} · ${t(`op.zustand.${p.zustand}` as Key)}` : undefined} {close} {trail}>
  {#if p}
    <dl class="facts eins">
      <div class="fact"><dt>{t('op.betrag')}</dt><dd class="betrag">{geld(p.betrag)}</dd></div>
      <div class="fact"><dt>{t('op.gezahlt.label')}</dt><dd class="betrag">{geld(p.gezahlt)}</dd></div>
      <div class="fact"><dt>{t('op.rest')}</dt><dd class="betrag" data-testid="rest">{geld(p.rest)}</dd></div>
      <div class="fact"><dt>{t('op.datum')}</dt><dd>{datum(p.datum)}{p.leistungsdatum && p.leistungsdatum !== p.datum ? ` · ${t('beleg.feld.leistungsdatum')} ${datum(p.leistungsdatum)}` : ''}</dd></div>
      {#if ausgebucht}<div class="fact"><dt>{t('opd.aus')}</dt><dd><a href={href(`/auswertungen/journal/${ausgebucht.buchung_id}`)} data-testid="ausfall">{geld(ausgebucht.betrag)} · {datum(ausgebucht.datum)}</a></dd></div>{/if}
      <div class="fact"><dt>{t('op.alter')}</dt><dd>{t('op.tage', { n: p.alter_tage })}</dd></div>
      <!-- An Anzahlungsrechnung has no Buchung: the Posten is the Rechnung itself. -->
      {#if p.art === 'anzahlung'}<div class="fact"><dt>{t('re.art.anzahlung')}</dt><dd><a href={href(`/einnahmen/rechnungen/${p.posten_id}`)}>{p.rechnungsnummer}</a></dd></div>
      {:else}<div class="fact"><dt>{t('op.buchung')}</dt><dd><a href={href(`/auswertungen/journal/${p.buchung_id}`)}>{t('abgleich.buchung', { nr: p.nummer })}</a></dd></div>{/if}
      {#if p.beleg_ids.length}<div class="fact"><dt>{t('nav.belege')}</dt><dd>{#each p.beleg_ids as b, i (b)}<a href={href(`/belege/alle/${b}`)}>{p.rechnungsnummer && i === 0 ? p.rechnungsnummer : t('op.beleg_ansehen')}</a> {/each}</dd></div>{/if}
    </dl>

    <h3>{t('op.zahlungen')}</h3>
    <ul class="rows">
      {#each p.zahlungen as z (z.zahlung_id)}
        <li class="row static zahl" class:storno={z.storniert}>
          <span>{datum(z.datum)} · {t(`op.weg.${z.weg}` as Key)}{z.storniert ? ` · ${t('op.storniert')}` : ''}</span>
          <span><a href={href(`/auswertungen/journal/${z.buchung_id}`)}>{t('abgleich.buchung', { nr: z.nummer })}</a>{#each z.umsatz_ids as u (u)} · <a href={href(`/ausgaben/zahlungen/${u}`)}>{t('abgleich.bankumsatz')}</a>{/each}</span>
          <span class="betrag">{geld(z.betrag)}</span>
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
          <label class="field"><span>{t('zahlungen.bankkonto')}</span><select bind:value={f.konto}>{#each konten as k (k.bankkonto_id)}<option value={k.bankkonto_id}>{k.name}</option>{/each}</select></label>
        {/if}
        {#if weitere.length}
          <fieldset>
            <legend>{t('op.weitere')}</legend>
            {#each weitere as w (w.posten_id)}
              <label class="check"><input type="checkbox" value={w.posten_id} bind:group={mit} /><span>{w.text} · {datum(w.datum)} · <span class="betrag">{geld(w.rest)}</span></span></label>
            {/each}
          </fieldset>
        {/if}
      </form>
    {/if}
    {#if p.art === 'forderung' && p.zustand === 'offen' && !erfassen}
      <section class="note" data-testid="ausfall">
        <p><strong>{t('opd.aus')}</strong>: {t('opd.aus.when')}</p>
        <p class="small quiet">{t('opd.aus.tip')}</p>
        <div><button type="button" class="btn" onclick={() => (ausfall = true)}>{t('opd.aus.do')}</button></div>
      </section>
      <Forderungsausfall bind:open={ausfall} postenId={postenId} betrag={p.rest} ondone={() => (zaehlen(), laden())} />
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
    {:else if p && p.zustand === 'offen'}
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
