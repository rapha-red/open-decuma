<script lang="ts">
  import Glosse from '../lib/Glosse.svelte'
  // Buchung detail: its lines, who booked it and why (Actor and Begründung from the Command-Log),
  // its Storno or Korrektur, and its Belege. "Stornieren" writes the full reversal as a Buchung of
  // its own; "Korrigieren" of a captured Buchung opens its Vorgang, where the Belegdaten change.
  import { command, query } from '../lib/api'
  import { app, zaehlen } from '../lib/app.svelte'
  import { t, datum } from '../lib/i18n.svelte'
  import { toast } from '../lib/toast.svelte'
  import { geld, dorthin, type Buchung } from '../lib/buch'
  import { wer } from '../lib/wer'
  import Sheet from '../lib/Sheet.svelte'
  import Confirm from '../lib/Confirm.svelte'
  import Refusal from '../lib/Refusal.svelte'

  let {
    buchungId,
    close,
    trail,
    kontoHref = (k: string) => dorthin(`/auswertungen/kontenplan/${k}`),
    belegHref = (id: string, _i: number) => dorthin(`/belege/alle/${id}`),
  }: { buchungId: string; close: string; trail: [string, string][]; kontoHref?: (konto: string) => string; belegHref?: (belegId: string, i: number) => string } = $props()
  let b = $state<Buchung | null>(null)
  let error = $state<unknown>(null)
  const laden = () => query('buchung.lesen', { buchung_id: buchungId }).then((x) => (b = x), (e) => (error = e))
  laden()

  let frage = $state(false)
  let grund = $state('')
  async function stornieren() {
    await command('buchung.stornieren', { buchung_id: buchungId }, { begruendung: grund.trim() || undefined })
    toast(t('toast.storniert'))
    zaehlen()
    await laden()
  }
</script>

{#if b}
  <Sheet title={t('buchung.nummer', { n: b.nummer }) + ' · ' + b.text} sub={datum(b.datum)} {close} {trail} wide>
    <Refusal {error} />
    {#if b.art === 'storno' && b.storno_von}<p class="note">{t('buchung.ist_storno')} <a href={dorthin(`/auswertungen/journal/${b.storno_von}`)}>{t('buchung.original')}</a></p>{/if}
    {#if b.storniert_durch}<p class="note">{t('buchung.wurde_storniert')} <a href={dorthin(`/auswertungen/journal/${b.storniert_durch}`)}>{t('buchung.zum_storno')}</a></p>{/if}
    {#if b.korrektur_von}<p class="quiet"><Glosse text={t('buchung.korrektur_von')} /> <a href={dorthin(`/auswertungen/journal/${b.korrektur_von}`)}>{t('buchung.original')}</a></p>{/if}
    {#if b.korrigiert_durch}<p class="quiet">{t('buchung.korrigiert_durch')} <a href={dorthin(`/auswertungen/journal/${b.korrigiert_durch}`)}>{t('buchung.zur_korrektur')}</a></p>{/if}
    <table class="zeilen" aria-label={t('buchung.zeilen')}>
      <thead>
        <tr>
          <th scope="col"><Glosse text={t('journal.konto')} /></th>
          {#if app.profi}<th scope="col"><Glosse text={t('buchung.steuerschluessel')} /></th>{/if}
          <th scope="col">{t('buchung.meldedatum')}</th>
          <th scope="col" class="betrag"><Glosse text={t('journal.soll')} /></th>
          <th scope="col" class="betrag"><Glosse text={t('journal.haben')} /></th>
        </tr>
      </thead>
      <tbody>
        {#each b.zeilen as z (z.pos)}
          <tr>
            <td><a href={kontoHref(z.konto)}>{#if app.profi}<span class="mono">{z.konto}</span> {/if}{z.konto_bezeichnung}</a></td>
            {#if app.profi}<td class="mono">{z.steuerschluessel ?? ''}</td>{/if}
            <td>{z.meldedatum ? datum(z.meldedatum) : ''}</td>
            <td class="betrag">{z.seite === 'soll' ? geld(z.betrag) : ''}</td>
            <td class="betrag">{z.seite === 'haben' ? geld(z.betrag) : ''}</td>
          </tr>
        {/each}
      </tbody>
      <tfoot><tr class="summe"><td colspan={app.profi ? 3 : 2}>{t('journal.summe_kurz')}</td><td class="betrag">{geld(b.soll)}</td><td class="betrag">{geld(b.haben)}</td></tr></tfoot>
    </table>
    <dl class="facts">
      <div class="fact"><dt>{t('buchung.wer')}</dt><dd>{wer(b.actor)} · {datum(b.erstellt_am, true)}</dd></div>
      <div class="fact"><dt><Glosse text={t('buchung.begruendung')} /></dt><dd>{b.begruendung || '–'}</dd></div>
      <div class="fact">
        <dt>{t('nav.belege')}</dt>
        <dd>{#each b.belege as x, i (x.beleg_id)}{i ? ', ' : ''}<a href={belegHref(x.beleg_id, i)}>{t('beleg.nummer', { n: x.nummer })}</a>{/each}</dd>
      </div>
    </dl>
    {#snippet foot()}
      {#if b}<a class="link-btn" href={`#/verlauf?f.objekt_id=${b.buchung_id}`}>{t('log.dieses')}</a>{/if}
      {#if b && b.art === 'buchung' && !b.storniert_durch}
        {#if b.vorgang_id}<a class="btn" href={dorthin(`/eingang/${b.vorgang_id}`)}>{t('vorgang.korrigieren')}</a>{/if}
        <button type="button" class="btn" onclick={() => ((grund = ''), (frage = true))}>{t('buchung.stornieren')}</button>
      {/if}
    {/snippet}
  </Sheet>
  <Confirm bind:open={frage} title={t('buchung.stornieren.frage', { n: b.nummer })} action={t('buchung.stornieren')} onconfirm={stornieren}>
    <p>{t('buchung.stornieren.was')}</p>
    <label class="field"><span><Glosse text={t('vorgang.begruendung')} imLink /></span><input bind:value={grund} /></label>
  </Confirm>
{:else}
  <Refusal {error} />
{/if}
