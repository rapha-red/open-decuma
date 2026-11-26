<script lang="ts">
  // Ausgaben > Wiederkehrend (prototype route #/ausgaben/wiederkehrend): recurring expenses from a
  // contract. A run records the expected expense and books nothing; the payment or the Beleg of the
  // month completes it. The contract is the Beleg of the whole series.
  import { command, hochladen, type Schemas, type Warnung } from '../lib/api'
  import { t, datum } from '../lib/i18n.svelte'
  import { toast } from '../lib/toast.svelte'
  import { geld, kategorien, type Kategorie } from '../lib/buch'
  import { liste } from '../lib/liste'
  import { heute } from '../lib/mandant'
  import { tip } from '../lib/tip'
  import type { Partner } from '../lib/einnahmen.svelte'
  import type { Key } from '../lib/strings'
  import Table, { type Col } from '../lib/Table.svelte'
  import Refusal from '../lib/Refusal.svelte'
  import Warnungen from '../lib/Warnungen.svelte'

  type Fix = Schemas['Fixkosten']
  const INTERVALLE = ['monat', 'quartal', 'jahr'] as const
  const offen = (f: Fix) => f.laeufe.filter((l) => l.zustand === 'erwartet').length
  const cols = $derived<Col<Fix>[]>([
    { key: 'lieferant', label: t('fx.lieferant'), value: (f) => f.lieferant },
    { key: 'kategorie', label: t('fx.kategorie'), value: (f) => kats.find((k) => k.schluessel === f.kategorie)?.satz ?? f.kategorie },
    { key: 'intervall', label: t('fx.intervall'), tip: t('fx.intervall.tip'), options: INTERVALLE.map((i) => [i, t(`se.i.${i}` as Key)]), value: (f) => t(`se.i.${f.intervall}` as Key) },
    { key: 'naechster_termin', label: t('fx.next'), tip: t('fx.next.tip'), sort: true, date: true, value: (f) => (f.naechster_termin ? datum(f.naechster_termin) : t(`fx.z.${f.zustand}` as Key)) },
    { key: 'offen', label: t('fx.offen'), tip: t('fx.offen.tip'), value: (f) => String(offen(f)) },
    { key: 'brutto', label: t('fx.betrag'), sort: true, value: (f) => geld(f.brutto) },
  ])
  let reload = $state(0)
  let error = $state<unknown>(null)
  let warnungen = $state<Warnung[]>([])

  let lieferanten = $state<Partner[]>([])
  let kats = $state<Kategorie[]>([])
  $effect(() => {
    liste<Partner>('business_partner.list', { filter: { role: ['lieferant'], archived: ['nein'] }, sort: 'name', seite: 1, pro: 500 }).then((r) => (lieferanten = r.rows), () => {})
    kategorien().then((k) => (kats = k.filter((x) => x.richtung === 'ausgabe')), () => {})
  })
  const f = $state({ lieferant_id: '', kategorie: '', intervall: 'monat' as (typeof INTERVALLE)[number], brutto: '', netto: '', steuer: '', steuersatz: '', erster_termin: heute(), ende: '', vertragsdatum: heute(), zeitraum: '' as '' | 'ja' | 'nein' })
  const a = $state({ aussteller_anschrift: '', aussteller_steuernummer: '', empfaenger: '', empfaenger_anschrift: '', rechnungsnummer: '', leistung: '' })
  const ANGABEN = [['aussteller_anschrift', 'fx.a.anschrift'], ['aussteller_steuernummer', 'fx.a.steuernummer'], ['empfaenger', 'fx.a.empfaenger'], ['empfaenger_anschrift', 'fx.a.empfaenger_anschrift'], ['rechnungsnummer', 'fx.a.nummer'], ['leistung', 'fx.a.leistung']] as const
  // The Lieferant's address and numbers as master data know them, to be checked against the contract.
  $effect(() => {
    const l = lieferanten.find((x) => x.geschaeftspartner_id === f.lieferant_id)
    if (!l) return
    a.aussteller_anschrift = [l.strasse, [l.plz, l.ort].filter(Boolean).join(' ')].filter(Boolean).join(', ')
    a.aussteller_steuernummer = l.ust_idnr ?? l.steuernummer ?? ''
  })
  let vertrag = $state<FileList | null>(null)
  let busy = $state(false)
  const zahl = (s: string) => (s.trim() ? s.trim().replace(/\.(?=\d{3})/g, '').replace(',', '.') : undefined)

  async function anlegen(e: SubmitEvent) {
    e.preventDefault()
    busy = true
    error = null
    warnungen = []
    try {
      const datei = vertrag?.[0]
      if (!datei) throw new Error(t('fx.vertrag'))
      const { hash } = await hochladen(datei)
      const b = await command('beleg.deliver', { seiten: [hash], kanal: 'app' } as never)
      const r = await command('recurring_expense.create', {
        lieferant_id: f.lieferant_id,
        kategorie: f.kategorie,
        brutto: zahl(f.brutto),
        netto: zahl(f.netto),
        steuer: zahl(f.steuer),
        steuersatz: zahl(f.steuersatz),
        angaben: Object.fromEntries(Object.entries(a).filter(([, v]) => v.trim()).map(([k, v]) => [k, v.trim()])),
        intervall: f.intervall,
        erster_termin: f.erster_termin,
        ende: f.ende || undefined,
        vertrag_beleg_id: (b as { beleg_id: string }).beleg_id,
        vertragsdatum: f.vertragsdatum,
        zeitraum_je_rate: f.zeitraum === 'ja',
      } as never)
      warnungen = r.warnungen ?? []
      toast(t('fx.added'))
      f.brutto = f.netto = f.steuer = f.ende = ''
      vertrag = null
      reload++
    } catch (err) {
      error = err
    } finally {
      busy = false
    }
  }
</script>

<Refusal {error} />
<Warnungen {warnungen} />
<Table label={t('fx.tab')} columns={cols} liste="recurring_expense.list" {reload} />

<form class="add" onsubmit={anlegen} aria-label={t('fx.add')}>
  <label class="field grow"><span>{t('fx.lieferant')}</span>
    <select bind:value={f.lieferant_id} required aria-label={t('fx.lieferant')}><option value="" disabled>{lieferanten.length ? t('fx.lieferant.waehlen') : t('fx.lieferant.keiner')}</option>{#each lieferanten as l (l.geschaeftspartner_id)}<option value={l.geschaeftspartner_id}>{l.name}</option>{/each}</select>
  </label>
  <label class="field grow"><span>{t('fx.kategorie')}</span>
    <select bind:value={f.kategorie} required aria-label={t('fx.kategorie')}><option value="" disabled>{t('fx.kategorie.waehlen')}</option>{#each kats as k (k.schluessel)}<option value={k.schluessel}>{k.satz}</option>{/each}</select>
  </label>
  <label class="field"><span>{t('fx.intervall')}</span>
    <select bind:value={f.intervall}>{#each INTERVALLE as i (i)}<option value={i}>{t(`se.i.${i}` as Key)}</option>{/each}</select>
  </label>
  <label class="field amt"><span>{t('fx.brutto')}</span><input class="num" inputmode="decimal" bind:value={f.brutto} placeholder="0,00" required /></label>
  <label class="field amt"><span>{t('fx.netto')}</span><input class="num" inputmode="decimal" bind:value={f.netto} placeholder="0,00" /></label>
  <label class="field amt"><span use:tip={t('fx.steuer.tip')}>{t('fx.steuer')}</span><input class="num" inputmode="decimal" bind:value={f.steuer} placeholder="0,00" /></label>
  <label class="field"><span>{t('fx.erster')}</span><input type="date" bind:value={f.erster_termin} required /></label>
  <label class="field"><span use:tip={t('fx.ende.tip')}>{t('fx.ende')}</span><input type="date" bind:value={f.ende} min={f.erster_termin} /></label>
  <label class="field grow"><span use:tip={t('fx.vertrag.tip')}>{t('fx.vertrag')}</span><input type="file" accept="application/pdf,image/*" bind:files={vertrag} required /></label>
  <label class="field"><span>{t('fx.vertragsdatum')}</span><input type="date" bind:value={f.vertragsdatum} required /></label>
  <label class="field amt"><span>{t('fx.steuersatz')}</span><input class="num" inputmode="decimal" bind:value={f.steuersatz} placeholder="19" /></label>
  <fieldset class="wide">
    <legend>{t('fx.angaben')}</legend>
    <p class="quiet small">{t('fx.angaben.hilfe')}</p>
    <div class="add inner">
      {#each ANGABEN as [k, key] (k)}<label class="field grow"><span>{t(key)}</span><input bind:value={a[k]} autocomplete="off" /></label>{/each}
    </div>
  </fieldset>
  <fieldset class="wide">
    <legend>{t('fx.zeitraum.frage')}</legend>
    <p class="quiet small">{t('fx.zeitraum.hilfe')}</p>
    <label class="check"><input type="radio" name="fx-zeitraum" value="ja" bind:group={f.zeitraum} required /><span>{t('fx.ja')}</span></label>
    <label class="check"><input type="radio" name="fx-zeitraum" value="nein" bind:group={f.zeitraum} /><span>{t('fx.nein')}</span></label>
  </fieldset>
  <button class="btn primary" disabled={busy}>{t('fx.add')}</button>
</form>

<style>
  .add {
    display: flex;
    flex-wrap: wrap;
    align-items: flex-end;
    gap: var(--s3);
    margin-top: var(--s5);
  }
  .add .field {
    display: flex;
    flex-direction: column;
    gap: var(--s1);
    min-width: 0;
  }
  .grow {
    flex: 1 1 220px;
  }
  .amt {
    width: 150px;
  }
  .wide {
    flex: 1 1 100%;
    min-width: 0;
    border: 0;
    padding: 0;
    margin: 0;
  }
  .inner {
    margin-top: var(--s2);
  }
  .add .btn {
    min-height: 38px;
  }
</style>
