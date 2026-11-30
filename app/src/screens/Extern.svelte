<script lang="ts">
  // Meldung "extern abgegeben": a Voranmeldung filed before or outside Decuma, recorded with its
  // Kennzahlen as transmitted, Transferticket, date and the Übertragungsprotokoll as evidence (kept,
  // not read). Afterwards its period is locked like an own Meldung; the Meldung shows the values
  // transmitted beside those the Buchungen give. One sheet for both uses: from the list of
  // Meldungen, and from an open Meldung (`?meldung=` sets the period).
  import { untrack } from 'svelte'
  import { hochladen } from '../lib/api'
  import { t, datum } from '../lib/i18n.svelte'
  import { route, go } from '../lib/router.svelte'
  import { tip } from '../lib/tip'
  import { toast } from '../lib/toast.svelte'
  import { cent, dezimal } from '../lib/buch'
  import { heute } from '../lib/mandant'
  import { lesen, ausfuehren, meldungLesen, labelVon, type Formular, type Meldungszeile } from '../lib/steuern'
  import Sheet from '../lib/Sheet.svelte'
  import Refusal from '../lib/Refusal.svelte'

  let { zeilen }: { zeilen: Meldungszeile[] } = $props()
  const close = '#/steuern/meldungen'
  const wahl = $derived(zeilen.filter((z) => z.state !== 'uebermittelt' && z.state !== 'berichtigung_noetig'))
  let meldung = $state(untrack(() => route.query.meldung ?? ''))
  $effect(() => {
    if (!meldung && wahl.length) meldung = wahl[0].meldung
  })
  const zeile = $derived(zeilen.find((z) => z.meldung === meldung))

  let formular = $state<Formular | null>(null)
  let genutzt = $state<string[]>([])
  let error = $state<unknown>(null)
  $effect(() => {
    const z = zeile
    if (!z) return
    lesen<Formular>('form_definition.get', { meldungsart: 'umsatzsteuer_voranmeldung', date: z.von }).then((f) => (formular = f), (e) => (error = e))
    // the Kennzahlen the Buchungen fill come first, the others fold away
    meldungLesen(z.meldung).then(
      (m) => (genutzt = m.kennzahlen.filter((k) => k.kennzahl && Number(k.gemeldet) !== 0).map((k) => k.kennzahl!)),
      () => (genutzt = []),
    )
  })
  const felder = $derived((formular?.kennzahlen ?? []).filter((k) => k.kennzahl && k.kennzahl !== '10' && k.kennzahl !== '83'))
  const zuerst = $derived(felder.filter((k) => genutzt.includes(k.kennzahl!)))
  const weitere = $derived(felder.filter((k) => !genutzt.includes(k.kennzahl!)))
  const euro = (k: Formular['kennzahlen'][number]) => (k.unit ? k.unit === 'euro' : k.kind === 'bemessungsgrundlage')

  let werte = $state<Record<string, string>>({})
  let ticket = $state('')
  let nachweis = $state('')
  let am = $state('')
  let datei = $state<File | null>(null)
  let busy = $state(false)

  /** "1.234,56" as the decimal string of the API; a euro field without cents as a whole number. */
  function alsWert(v: string, ganz: boolean) {
    const c = cent(v)
    if (c === null) return v.trim()
    return ganz && c % 100 === 0 ? String(c / 100) : dezimal(c)
  }
  async function speichern(e: SubmitEvent) {
    e.preventDefault()
    busy = true
    error = null
    try {
      const protokoll = datei ? (await hochladen(datei)).hash : undefined
      const w: Record<string, string> = {}
      for (const k of [...felder, { kennzahl: '83', kind: 'summe', unit: 'cent' } as Formular['kennzahlen'][number]]) {
        const v = werte[k.kennzahl!]?.trim()
        if (v) w[k.kennzahl!] = alsWert(v, euro(k))
      }
      const r = await ausfuehren('filing.record_external', { meldung, transmitted_on: am, transferticket: ticket.trim(), evidence: nachweis.trim(), werte: w, log: protokoll })
      toast([t('extern.gespeichert'), ...(r.warnings ?? []).map((x) => x.text)].join(' '))
      go(`/steuern/${r.meldung ?? meldung}`)
    } catch (x) {
      error = x
    } finally {
      busy = false
    }
  }
</script>

{#snippet feld(k: Formular['kennzahlen'][number])}
  <label class="field kz">
    <span><span class="term" use:tip={`${k.name}. ${k.quelle.text}`}>{labelVon(k)}</span> <span class="mono quiet">Kz {k.kennzahl}</span><br /><span class="quiet klein">{t(euro(k) ? 'extern.euro' : 'extern.cent')}</span></span>
    <input class="betrag" inputmode="decimal" placeholder={euro(k) ? '0' : '0,00'} autocomplete="off" bind:value={werte[k.kennzahl!]} aria-label={`Kz ${k.kennzahl}`} />
  </label>
{/snippet}

<Sheet title={t('extern.titel')} sub={t('extern.zeile')} {close} trail={[[t('steuern.meldungen'), close]]}>
  {#if !wahl.length}
    <p class="note">{t('extern.keiner')}</p>
  {:else}
    <form id="extern-form" class="extern" onsubmit={speichern}>
      <label class="field"><span>{t('extern.zeitraum')}</span>
        <select bind:value={meldung}>{#each wahl as z (z.meldung)}<option value={z.meldung}>{z.name}</option>{/each}</select>
      </label>
      <fieldset>
        <legend><span class="term" use:tip={t('extern.kz.tip')}>{t('extern.kz')}</span></legend>
        {#each zuerst as k (k.schluessel)}{@render feld(k)}{/each}
        <label class="field kz">
          <span><span class="term" use:tip={t('meldung.ergebnis.tip')}>{t('meldung.zahllast')}</span> <span class="mono quiet">Kz 83</span><br /><span class="quiet klein">{t('extern.cent')}</span></span>
          <input class="betrag" inputmode="decimal" placeholder="0,00" autocomplete="off" required bind:value={werte['83']} aria-label="Kz 83" />
        </label>
        {#if weitere.length}
          <details>
            <summary>{t('extern.weitere')}</summary>
            {#each weitere as k (k.schluessel)}{@render feld(k)}{/each}
          </details>
        {/if}
      </fieldset>
      <div class="paar">
        <label class="field"><span>{t('hand.ticket')}</span><input class="mono" bind:value={ticket} autocomplete="off" required={!nachweis.trim()} /></label>
        <label class="field"><span>{t('extern.am')}</span><input type="date" bind:value={am} max={heute()} required /></label>
      </div>
      {#if !ticket.trim()}
        <label class="field"><span>{t('extern.nachweis')}</span><input bind:value={nachweis} autocomplete="off" /></label>
      {/if}
      <div class="field">
        <span>{t('extern.protokoll')}</span>
        <div class="actions left">
          <label class="btn">{t('extern.protokoll.waehlen')}<input class="sr" type="file" accept=".pdf,image/*" onchange={(e) => (datei = e.currentTarget.files?.[0] ?? null)} /></label>
          <span class="quiet">{datei?.name ?? t('extern.protokoll.keins')}</span>
        </div>
        <p class="quiet klein">{t('extern.protokoll.zeile')}</p>
      </div>
      <p class="quiet">{t('extern.danach')}{zeile?.frist ? ' ' + t('frist.faellig', { datum: datum(zeile.frist.due_on) }) : ''}</p>
    </form>
    <Refusal {error} />
  {/if}
  {#snippet foot()}
    <a class="btn" href={close}>{t('aktion.abbrechen')}</a>
    {#if wahl.length}<button class="btn primary" form="extern-form" disabled={busy}>{t('aktion.speichern')}</button>{/if}
  {/snippet}
</Sheet>

<style>
  .extern {
    display: grid;
    gap: var(--s4);
  }
  fieldset {
    display: grid;
    gap: var(--s3);
    border: 0;
    padding: 0;
    margin: 0;
    min-width: 0;
  }
  legend {
    margin-bottom: var(--s2);
    font-weight: var(--fw-semibold);
  }
  .kz {
    display: grid;
    grid-template-columns: minmax(0, 1fr) 150px;
    align-items: center;
    gap: var(--s3);
  }
  .kz input {
    text-align: right;
  }
  details {
    display: grid;
    gap: var(--s3);
  }
  details .kz {
    margin-top: var(--s3);
  }
  summary {
    cursor: pointer;
    color: var(--ink-2);
  }
  .paar {
    display: grid;
    grid-template-columns: minmax(0, 1fr) 180px;
    gap: var(--s3);
  }
  .klein {
    font-size: var(--fs-xs);
  }
  @media (max-width: 760px) {
    .kz {
      grid-template-columns: minmax(0, 1fr) 120px;
    }
    .paar {
      grid-template-columns: 1fr;
    }
  }
</style>
