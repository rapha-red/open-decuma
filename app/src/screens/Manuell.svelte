<script lang="ts">
  import Glosse from '../lib/Glosse.svelte'
  // The manual Buchung of the Profi-Ansicht: an Entwurf with free lines that becomes a Buchung by
  // `buchung.buchen`. Soll equals Haben is enforced in the form; the evidence is a Beleg or
  // "Eigenbeleg erstellen" with a required Begründung. A line with a Steuerschlüssel is a gross
  // base line: the instance derives the tax lines, the form never names a tax Konto.
  import { command, query, type Schemas } from '../lib/api'
  import { t } from '../lib/i18n.svelte'
  import { go } from '../lib/router.svelte'
  import { toast } from '../lib/toast.svelte'
  import { liste } from '../lib/liste'
  import { heute } from '../lib/mandant'
  import { cent, dezimal, geld } from '../lib/buch'
  import Sheet from '../lib/Sheet.svelte'
  import Refusal from '../lib/Refusal.svelte'

  let { close }: { close: string } = $props()
  type L = { konto: string; seite: 'soll' | 'haben'; betrag: string; steuerschluessel: string; kostenstelle?: string }
  const f = $state({ datum: heute(), text: '', beleg: '', eigen: false, begruendung: '', empfaenger: '', zweck: '' })
  let zeilen = $state<L[]>([
    { konto: '', seite: 'soll', betrag: '', steuerschluessel: '' },
    { konto: '', seite: 'haben', betrag: '', steuerschluessel: '' },
  ])
  let konten = $state<Schemas['Konto'][]>([])
  let schluessel = $state<Schemas['Steuerschluessel'][]>([])
  let belege = $state<Schemas['Belegzeile'][]>([])
  let error = $state<unknown>(null)
  let busy = $state(false)
  query('kontenplan.lesen', {}).then((p) => (konten = p.klassen.flatMap((k) => k.konten)), (e) => (error = e))
  $effect(() => {
    query('steuerschluessel.gueltig', { datum: f.datum || heute() }).then((r) => (schluessel = r.eintraege), () => {})
  })
  // The Kostenstelle of a line is offered once one exists (active ones only).
  let kostenstellen = $state<{ kostenstelle_id: string; nummer: string; bezeichnung: string }[]>([])
  query('kostenstelle.liste', { filter: { zustand: ['aktiv'] }, pro_seite: 100 }).then((r) => (kostenstellen = r.zeilen as typeof kostenstellen), () => {})
  liste<Schemas['Belegzeile']>('belege.liste', { sort: '-eingang_am', seite: 1, pro: 100 }).then((p) => (belege = p.rows), () => {})

  const summe = (s: 'soll' | 'haben') => zeilen.filter((z) => z.seite === s).reduce((a, z) => a + (cent(z.betrag) ?? 0), 0)
  const differenz = $derived(summe('soll') - summe('haben'))

  async function buchen(e: SubmitEvent) {
    e.preventDefault()
    busy = true
    error = null
    try {
      const r = await command('buchung.buchen', {
        datum: f.datum,
        text: f.text.trim(),
        zeilen: zeilen.map((z) => ({ konto: z.konto.split(' ')[0], seite: z.seite, betrag: dezimal(cent(z.betrag) ?? 0), steuerschluessel: z.steuerschluessel || undefined, betrag_ist: z.steuerschluessel ? ('brutto' as const) : undefined, kostenstelle_id: z.kostenstelle || undefined })),
        belege: f.eigen || !f.beleg ? undefined : [f.beleg],
        eigenbeleg: f.eigen ? { begruendung: f.begruendung.trim(), empfaenger: f.empfaenger.trim(), zweck: f.zweck.trim() } : undefined,
      })
      toast([t('toast.gebucht'), ...(r.warnungen ?? []).map((w) => w.text)].join(' '))
      go(`/auswertungen/journal/${r.buchung_id}`)
    } catch (err) {
      error = err
    } finally {
      busy = false
    }
  }
</script>

<Sheet title={t('journal.manuell')} sub={t('manuell.sub')} {close} trail={[[t('auswertungen.journal'), close]]} wide>
  <form id="manuell" onsubmit={buchen}>
    <div class="satz zwei">
      <label class="field"><span>{t('journal.datum')}</span><input type="date" bind:value={f.datum} required /></label>
      <label class="field"><span>{t('journal.text')}</span><input bind:value={f.text} required /></label>
    </div>
    <datalist id="konten">{#each konten as k (k.nummer)}<option value={`${k.nummer} ${k.bezeichnung}`}></option>{/each}</datalist>
    {#each zeilen as z, i (i)}
      <fieldset class="zeile">
        <legend>{t('erfassen.zeile_n', { n: i + 1 })}</legend>
        <div class="satz">
          <label class="field"><span><Glosse text={t('journal.konto')} imLink /></span><input list="konten" bind:value={z.konto} required /></label>
          <label class="field"><span>{t('manuell.seite')}</span><select bind:value={z.seite}><option value="soll">{t('journal.soll')}</option><option value="haben">{t('journal.haben')}</option></select></label>
          <label class="field"><span>{t('manuell.betrag')}</span><input inputmode="decimal" bind:value={z.betrag} required /></label>
          <label class="field">
            <span><Glosse text={t('buchung.steuerschluessel')} /></span>
            <select bind:value={z.steuerschluessel}>
              <option value="">{t('manuell.ohne_steuer')}</option>
              {#each schluessel as s (s.schluessel)}<option value={s.schluessel}>{s.schluessel} · {s.bezeichnung}</option>{/each}
            </select>
          </label>
          {#if kostenstellen.length}
            <label class="field">
              <span>{t('kst')}</span>
              <select bind:value={z.kostenstelle}>
                <option value="">{t('kst.ohne')}</option>
                {#each kostenstellen as k (k.kostenstelle_id)}<option value={k.kostenstelle_id}>{k.nummer} {k.bezeichnung}</option>{/each}
              </select>
            </label>
          {/if}
        </div>
        {#if zeilen.length > 2}<button type="button" class="link-btn" onclick={() => zeilen.splice(i, 1)}>{t('erfassen.zeile.entfernen', { n: i + 1 })}</button>{/if}
      </fieldset>
    {/each}
    <p><button type="button" class="link-btn" onclick={() => zeilen.push({ konto: '', seite: differenz > 0 ? 'haben' : 'soll', betrag: '', steuerschluessel: '' })}>{t('manuell.zeile_hinzu')}</button></p>
    <dl class="summen">
      <div><dt><Glosse text={t('journal.soll')} /></dt><dd>{geld(summe('soll'))}</dd></div>
      <div><dt><Glosse text={t('journal.haben')} /></dt><dd>{geld(summe('haben'))}</dd></div>
    </dl>
    {#if differenz !== 0}<p class="note" role="status">{t('manuell.differenz', { betrag: geld(Math.abs(differenz)), seite: differenz > 0 ? t('journal.haben') : t('journal.soll') })}</p>{/if}

    <fieldset>
      <legend>{t('manuell.nachweis')}</legend>
      <label class="field">
        <span>{t('manuell.beleg')}</span>
        <select bind:value={f.beleg} disabled={f.eigen}>
          <option value="">{t('manuell.beleg.waehlen')}</option>
          {#each belege as b (b.beleg_id)}<option value={b.beleg_id}>{t('beleg.nummer', { n: b.nummer })}{b.aussteller ? ` · ${b.aussteller}` : ''}{b.brutto ? ` · ${geld(b.brutto)}` : ''}</option>{/each}
        </select>
      </label>
      <label class="check"><input type="checkbox" bind:checked={f.eigen} /><span>{t('manuell.eigenbeleg')}</span></label>
      {#if f.eigen}
        <label class="field"><span>{t('eigenbeleg.empfaenger')}</span><input bind:value={f.empfaenger} required /></label>
        <label class="field"><span>{t('eigenbeleg.zweck')}</span><input bind:value={f.zweck} required /></label>
        <label class="field"><span>{t('eigenbeleg.begruendung')}</span><textarea bind:value={f.begruendung} required rows="2"></textarea></label>
      {/if}
    </fieldset>
    <Refusal {error} />
  </form>
  {#snippet foot()}
    {#if differenz !== 0}<span class="quiet">{t('manuell.ausgleichen')}</span>{/if}
    <button type="submit" form="manuell" class="btn primary" disabled={busy || differenz !== 0}>{t('manuell.buchen')}</button>
  {/snippet}
</Sheet>
