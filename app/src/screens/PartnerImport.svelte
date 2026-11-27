<script lang="ts">
  // CSV import of Kunden or Lieferanten (`#/einnahmen/kunden/import`): the file, one row per
  // column with its first value and the field it maps to (proposed by the instance), a preview of
  // the first rows marked "neu" or "schon vorhanden" and the one line of the result. Nothing is
  // written before "Übernehmen"; the same Command with `vorschau: false` writes the new rows.
  import { command, type Schemas, type Warnung } from '../lib/api'
  import { t } from '../lib/i18n.svelte'
  import { go } from '../lib/router.svelte'
  import { toast } from '../lib/toast.svelte'
  import type { Key } from '../lib/strings'
  import Sheet from '../lib/Sheet.svelte'
  import Refusal from '../lib/Refusal.svelte'
  import Warnungen from '../lib/Warnungen.svelte'
  import Icon from '../lib/Icon.svelte'

  let { rolle, close, trail }: { rolle: 'kunde' | 'lieferant'; close: string; trail: [string, string][] } = $props()
  const FELDER = ['name', 'nummer', 'strasse', 'plz', 'ort', 'land', 'sitz', 'email_rechnung', 'ust_idnr', 'steuernummer', 'zahlungsziel_tage', 'kundenart']

  let input = $state<HTMLInputElement>()
  let datei = $state<{ name: string; inhalt: string } | null>(null)
  let vorschau = $state<Schemas['PartnerImport'] | null>(null)
  let zuordnung = $state<Record<string, string>>({})
  // For Kunden: the kind of every row without a value of its own; no silent default.
  let kundenart = $state('')
  let error = $state<unknown>(null)
  let warnungen = $state<Warnung[]>([])
  let busy = $state(false)
  // One key per file and mapping: a repeated click writes once.
  let schluessel = crypto.randomUUID()

  const art = () => (rolle === 'kunde' && kundenart ? (kundenart as 'unternehmer' | 'verbraucher') : undefined)
  const base64 = (f: File) =>
    new Promise<string>((ok, fail) => {
      const r = new FileReader()
      r.onload = () => ok(String(r.result).split(',')[1] ?? '')
      r.onerror = () => fail(r.error)
      r.readAsDataURL(f)
    })
  async function nehmen(files: FileList | null) {
    const f = files?.[0]
    if (!f) return
    datei = { name: f.name, inhalt: await base64(f) }
    zuordnung = {}
    await pruefen()
  }
  async function pruefen() {
    if (!datei) return
    error = null
    schluessel = crypto.randomUUID()
    try {
      const r = await command('business_partner.import', { content: datei.inhalt, role: rolle, preview: true, assignment: Object.keys(zuordnung).length ? zuordnung : undefined, customer_kind: art() })
      vorschau = r
      warnungen = r.warnings ?? []
      zuordnung = Object.fromEntries(r.columns.map((s) => [s.name, s.feld]))
    } catch (e) {
      error = e
    }
  }
  async function uebernehmen() {
    busy = true
    error = null
    try {
      const r = await command('business_partner.import', { content: datei!.inhalt, role: rolle, preview: false, assignment: zuordnung, customer_kind: art() }, { idempotencyKey: schluessel })
      toast(r.result)
      go(close)
    } catch (e) {
      error = e
    } finally {
      busy = false
    }
  }
</script>

<Sheet title={t(rolle === 'kunde' ? 'imp.titel.kunde' : 'imp.titel.lieferant')} sub={t('imp.zeile')} {close} {trail} wide>
  <div class="actions left">
    <button type="button" class="btn" onclick={() => input?.click()}><Icon name="hochladen" size={18} />{t(datei ? 'imp.andere' : 'imp.datei')}</button>
    {#if datei}<span class="mono small" data-testid="csv-datei">{datei.name}</span>{/if}
  </div>
  <input bind:this={input} hidden type="file" accept=".csv,.txt,text/csv" data-testid="csv" onchange={(e) => nehmen(e.currentTarget.files)} />
  {#if rolle === 'kunde'}
    <label class="field unter"><span>{t('imp.kundenart')}</span>
      <select value={kundenart} onchange={(e) => ((kundenart = e.currentTarget.value), pruefen())}>
        <option value="">{t('imp.kundenart.datei')}</option><option value="unternehmer">{t('imp.kundenart.unternehmer')}</option><option value="verbraucher">{t('imp.kundenart.verbraucher')}</option>
      </select>
    </label>
  {/if}
  <Refusal {error} />
  {#if vorschau}
    <h3>{t('imp.zuordnung')}</h3>
    <ul class="rows">
      {#each vorschau.columns as s (s.column)}
        <li class="row static zuo">
          <span><strong>{s.name}</strong><br /><span class="quiet small">{s.first_value || t('imp.leer')}</span></span>
          <label><span class="sr">{t('imp.ziel', { spalte: s.name })}</span>
            <select value={zuordnung[s.name]} onchange={(e) => ((zuordnung[s.name] = e.currentTarget.value), pruefen())}>
              <option value="nicht_uebernehmen">{t('imp.nicht')}</option>
              {#each FELDER as f (f)}<option value={f} disabled={f !== zuordnung[s.name] && Object.values(zuordnung).includes(f)}>{t(`imp.feld.${f}` as Key)}</option>{/each}
            </select>
          </label>
        </li>
      {/each}
    </ul>
    <h3>{t('imp.vorschau')}</h3>
    <div class="scroll">
      <table class="zeilen">
        <thead><tr><th scope="col">{t('imp.zeile_nr')}</th><th scope="col">{t('gp.name')}</th><th scope="col">{t('imp.stand')}</th></tr></thead>
        <tbody>
          {#each vorschau.rows as z (z.zeile)}
            <tr data-status={z.status}><td>{z.zeile}</td><td>{z.name}</td><td><span class="status" class:an={z.status === 'neu'} class:attn={z.status === 'fehler'}>{t(`imp.s.${z.status}` as Key)}</span>{z.error ? ` ${z.error}` : ''}</td></tr>
          {/each}
        </tbody>
      </table>
    </div>
    <p class="note" data-testid="imp-ergebnis">{vorschau.result}</p>
    <Warnungen {warnungen} />
  {:else}
    <p class="note">{t('imp.start')}</p>
  {/if}
  {#snippet foot()}
    <a class="btn" href={close}>{t('aktion.abbrechen')}</a>
    <button type="button" class="btn primary" disabled={busy || !vorschau?.neu} onclick={uebernehmen}>{t('imp.uebernehmen', { n: vorschau?.neu ?? 0 })}</button>
  {/snippet}
</Sheet>

<style>
  .zuo {
    grid-template-columns: minmax(0, 1fr) minmax(0, 1fr);
  }
  .zuo select {
    width: 100%;
  }
  .scroll {
    overflow-x: auto;
  }
</style>
