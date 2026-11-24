<script lang="ts">
  // An own Rechnung written elsewhere (`#/einnahmen/rechnungen/hochladen`): the document is stored
  // as the Beleg, Kunde, number, dates, net amount and rate are typed, and it is booked like one
  // written here. It keeps its own number; a number that exists or a gap only warns.
  import { command, hochladen, type Warnung } from '../lib/api'
  import { t } from '../lib/i18n.svelte'
  import { go } from '../lib/router.svelte'
  import { toast } from '../lib/toast.svelte'
  import { cent, dezimal } from '../lib/buch'
  import { liste } from '../lib/liste'
  import { heute } from '../lib/mandant'
  import { hinweis, type Partner } from '../lib/einnahmen.svelte'
  import Sheet from '../lib/Sheet.svelte'
  import Refusal from '../lib/Refusal.svelte'
  import Icon from '../lib/Icon.svelte'

  let { close, trail }: { close: string; trail: [string, string][] } = $props()
  let kunden = $state<Partner[]>([])
  liste<Partner>('geschaeftspartner.liste', { filter: { rolle: ['kunde'], archiviert: ['nein'] }, sort: 'name', seite: 1, pro: 500 }).then((r) => (kunden = r.rows), () => {})

  let input = $state<HTMLInputElement>()
  let ziehen = $state(false)
  let datei = $state<{ name: string; hash: string } | null>(null)
  const f = $state({ kunde_id: '', nummer: '', rechnungsdatum: heute(), faellig_am: '', leistungsdatum: heute(), netto: '', steuersatz: '19' })
  let error = $state<unknown>(null)
  let busy = $state(false)
  const schluessel = crypto.randomUUID()

  async function nehmen(files: FileList | null) {
    const x = files?.[0]
    if (!x) return
    error = null
    try {
      datei = { name: x.name, hash: (await hochladen(x)).hash }
    } catch (e) {
      error = e
    }
  }
  async function speichernJetzt(e: SubmitEvent) {
    e.preventDefault()
    busy = true
    error = null
    const c = cent(f.netto)
    try {
      const r = await command(
        'rechnung.einliefern',
        {
          kunde_id: f.kunde_id,
          nummer: f.nummer.trim(),
          rechnungsdatum: f.rechnungsdatum,
          faellig_am: f.faellig_am || undefined,
          leistungsdatum: f.leistungsdatum || undefined,
          netto: c === null ? f.netto : dezimal(c),
          steuersatz: f.steuersatz,
          seiten: datei ? [datei.hash] : undefined,
        },
        { idempotencyKey: schluessel },
      )
      hinweis.warnungen = (r.warnungen ?? []) as Warnung[]
      toast(t('re.hochgeladen'))
      go(`/einnahmen/rechnungen/${r.rechnung_id}`)
    } catch (err) {
      error = err
    } finally {
      busy = false
    }
  }
</script>

<Sheet title={t('re.hochladen')} sub={t('re.hochladen.zeile')} {close} {trail}>
  <div
    class="drop"
    class:ziehen
    role="region"
    aria-label={t('re.hochladen.ablegen')}
    ondragover={(e) => (e.preventDefault(), (ziehen = true))}
    ondragleave={() => (ziehen = false)}
    ondrop={(e) => {
      e.preventDefault()
      ziehen = false
      nehmen(e.dataTransfer?.files ?? null)
    }}
  >
    <Icon name="hochladen" size={28} />
    {#if datei}
      <p data-testid="re-datei"><strong>{datei.name}</strong></p>
      <button type="button" class="link-btn" onclick={() => input?.click()}>{t('imp.andere')}</button>
    {:else}
      <p>{t('re.hochladen.ablegen')}</p>
      <button type="button" class="btn" onclick={() => input?.click()}>{t('imp.datei')}</button>
      <p class="quiet small">{t('re.hochladen.ohne')}</p>
    {/if}
  </div>
  <input bind:this={input} hidden type="file" accept="application/pdf,image/*" data-testid="re-dokument" onchange={(e) => nehmen(e.currentTarget.files)} />
  <form id="re-hoch" class="unter" onsubmit={speichernJetzt}>
    <label class="field"><span>{t('re.kunde')}</span>
      <select bind:value={f.kunde_id} required aria-label={t('re.kunde')}><option value="" disabled>{t('re.kunde.waehlen')}</option>{#each kunden as k (k.geschaeftspartner_id)}<option value={k.geschaeftspartner_id}>{k.name}</option>{/each}</select>
    </label>
    <div class="paar">
      <label class="field"><span>{t('re.nummer')}</span><input class="mono" bind:value={f.nummer} required autocomplete="off" /></label>
      <label class="field"><span>{t('re.datum')}</span><input type="date" bind:value={f.rechnungsdatum} required /></label>
    </div>
    <div class="paar">
      <label class="field"><span>{t('re.leistungsdatum')}</span><input type="date" bind:value={f.leistungsdatum} /></label>
      <label class="field"><span>{t('re.faellig')}</span><input type="date" bind:value={f.faellig_am} /></label>
    </div>
    <div class="paar">
      <label class="field"><span>{t('re.netto')}</span><input inputmode="decimal" bind:value={f.netto} required placeholder="0,00" /></label>
      <label class="field"><span>{t('re.steuersatz')}</span><select bind:value={f.steuersatz}>{#each ['19', '7', '0'] as s (s)}<option value={s}>{s} %</option>{/each}</select></label>
    </div>
    <p class="quiet small">{t('re.hochladen.nummer')}</p>
  </form>
  <Refusal {error} />
  {#snippet foot()}
    <a class="btn" href={close}>{t('aktion.abbrechen')}</a>
    <button type="submit" form="re-hoch" class="btn primary" disabled={busy}>{t('aktion.speichern')}</button>
  {/snippet}
</Sheet>
