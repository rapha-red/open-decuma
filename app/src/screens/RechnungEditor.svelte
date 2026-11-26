<script lang="ts">
  // The plain editor of a Rechnung (`#/einnahmen/rechnungen/neu`, or an Entwurf by its id): Kunde,
  // positions, Leistungsdatum, payment terms and free text in Markdown, beside the page as it will
  // read. The Entwurf is kept on the instance while typing, so the page shows the treatment, tax
  // and notes the rules derive. "Ausstellen und senden" does both after one confirmation; "Nur
  // ausstellen" beside it. The number comes only with issuing.
  import { untrack } from 'svelte'
  import { command, query, Problem, type Warnung } from '../lib/api'
  import { t } from '../lib/i18n.svelte'
  import { go } from '../lib/router.svelte'
  import { toast } from '../lib/toast.svelte'
  import { cent, dezimal, eingabe, geld, kategorien, type Kategorie } from '../lib/buch'
  import { liste } from '../lib/liste'
  import { heute } from '../lib/mandant'
  import { hinweis, logo, type Partner, type Produkt, type Rechnung, type Rechnungsangaben, type Rechnungszeile } from '../lib/einnahmen.svelte'
  import Sheet from '../lib/Sheet.svelte'
  import Confirm from '../lib/Confirm.svelte'
  import Refusal from '../lib/Refusal.svelte'
  import Warnungen from '../lib/Warnungen.svelte'
  import Seite from '../lib/Seite.svelte'
  import Icon from '../lib/Icon.svelte'

  let { entwurf = null, close, trail, fertig }: { entwurf?: Rechnung | null; close: string; trail: [string, string][]; fertig?: () => void } = $props()

  type Zeile = { produkt_id: string; bezeichnung: string; menge: string; einheit: string; preis: string; kategorie: string }
  const FREI = ''
  let kunden = $state<Partner[]>([])
  let produkte = $state<Produkt[]>([])
  let kats = $state<Kategorie[]>([])
  let angaben = $state<Rechnungsangaben | null>(null)
  let bildLogo = $state<string | null>(null)
  liste<Partner>('geschaeftspartner.liste', { filter: { rolle: ['kunde'], archiviert: ['nein'] }, sort: 'name', seite: 1, pro: 500 }).then((r) => (kunden = r.rows), () => {})
  liste<Produkt>('produkt.liste', { filter: { archiviert: ['nein'] }, sort: 'name', seite: 1, pro: 500 }).then((r) => (produkte = r.rows), () => {})
  kategorien().then((k) => (kats = k.filter((x) => x.richtung === 'einnahme')), () => {})
  query('rechnungsangaben.lesen', {}).then(
    async (a) => ((angaben = a), (bildLogo = await logo(a.logo))),
    () => {},
  )

  const start = untrack(() => entwurf)
  let r = $state<Rechnung | null>(start)
  let kunde = $state(start?.kunde.geschaeftspartner_id ?? '')
  let zeilen = $state<Zeile[]>(
    start?.positionen.map((p) => ({ produkt_id: p.produkt_id ?? FREI, bezeichnung: p.bezeichnung, menge: String(p.menge), einheit: p.einheit, preis: eingabe(cent(String(p.preis_netto))), kategorie: p.produkt_id ? '' : p.kategorie })) ?? [
      { produkt_id: FREI, bezeichnung: '', menge: '1', einheit: '', preis: '', kategorie: '' },
    ],
  )
  let leistungsdatum = $state(start?.leistungsdatum ?? (start?.leistungszeitraum ? '' : heute()))
  // A period instead of one day; with "Teilleistungen" the Entgelt is agreed per month.
  let zeitraum = $state(!!start?.leistungszeitraum)
  let von = $state(start?.leistungszeitraum?.von ?? '')
  let bis = $state(start?.leistungszeitraum?.bis ?? '')
  let teil = $state(!!start?.teilleistungen)
  let termin = $state(!!start?.zahlungstermin_vereinbart)
  let ziel = $state(start?.zahlungsziel_tage == null ? '' : String(start.zahlungsziel_tage))
  let text = $state(start?.text ?? '')
  // The type switch: Rechnung, Anzahlungsrechnung (expected time of the service, or not agreed)
  // or Schlussrechnung (the Anzahlungsrechnungen of the order, deducted by the instance).
  type Art = 'rechnung' | 'anzahlung' | 'schluss'
  const eigeneArt = !start || ['rechnung', 'anzahlung', 'schluss'].includes(start.art)
  let art = $state<Art>(eigeneArt && start ? (start.art as Art) : 'rechnung')
  let nichtVereinbart = $state(!!start?.service_time_not_agreed)
  // An Anzahlungsrechnung over a payment already received: its day (BT-7 before the invoice date).
  let erhalten = $state(start?.received_on ?? '')
  let anzahlungen = $state<string[]>(start?.anzahlungen ?? [])
  let offeneAnz = $state<Rechnungszeile[]>([])
  $effect(() => {
    if (art !== 'schluss' || !kunde) return
    liste<Rechnungszeile>('rechnung.liste', { filter: { art: ['anzahlung'], kunde_id: [kunde] }, sort: 'nummer', seite: 1, pro: 100 }).then(
      (l) => (offeneAnz = l.rows.filter((x) => !['entwurf', 'storniert', 'settled'].includes(x.zustand) || anzahlungen.includes(x.rechnung_id))),
      () => {},
    )
  })
  let error = $state<unknown>(null)
  let warnungen = $state<Warnung[]>([])
  // A position whose treatment the rule cannot derive asks for its Kategorie.
  const fragtKategorie = $derived(error instanceof Problem && `${error.detail} ${error.next_step ?? ''}`.includes('Kategorie'))
  // Kategorie chosen by hand for a Produkt line, once asked.
  let wahl = $state<Record<number, string>>({})

  const produkt = (id: string) => produkte.find((p) => p.produkt_id === id)
  function waehle(z: Zeile, id: string) {
    z.produkt_id = id
    const p = produkt(id)
    if (p) Object.assign(z, { bezeichnung: p.name, einheit: p.einheit, preis: eingabe(cent(String(p.preis_netto))), kategorie: '' })
  }
  const vollstaendig = (z: Zeile) => !!z.produkt_id || !!z.bezeichnung.trim()
  const eingabeVon = () => ({
    kunde_id: kunde,
    positionen: zeilen.flatMap((z, i) => (vollstaendig(z) ? [{ z, i }] : [])).map(({ z, i }) => {
      const c = cent(z.preis)
      if (z.produkt_id) return { produkt_id: z.produkt_id, menge: z.menge || '1', preis_netto: c === null ? undefined : dezimal(c), kategorie: wahl[i] || undefined }
      return { bezeichnung: z.bezeichnung.trim(), menge: z.menge || '1', einheit: z.einheit.trim() || undefined, preis_netto: c === null ? undefined : dezimal(c), kategorie: z.kategorie || undefined }
    }),
    leistungsdatum: zeitraum || (art === 'anzahlung' && nichtVereinbart) ? undefined : leistungsdatum || undefined,
    leistungszeitraum: zeitraum && von && bis ? { von, bis } : undefined,
    teilleistungen: zeitraum && teil ? true : undefined,
    zahlungstermin_vereinbart: termin || undefined,
    zahlungsziel_tage: ziel === '' ? undefined : Number(ziel),
    text: text.trim() ? text : undefined,
    art: eigeneArt ? art : undefined,
    anzahlungen: art === 'schluss' && anzahlungen.length ? anzahlungen : undefined,
    service_time_not_agreed: art === 'anzahlung' && nichtVereinbart ? true : undefined,
    received_on: art === 'anzahlung' && erhalten ? erhalten : undefined,
  })

  // ---- keeping the Entwurf on the instance while typing ----
  let gespeichert = $state(start ? JSON.stringify(eingabeVon()) : '')
  let laeuft: Promise<void> = Promise.resolve()
  function sichern(): Promise<void> {
    laeuft = laeuft.then(async () => {
      const e = eingabeVon()
      const json = JSON.stringify(e)
      if (!kunde || !e.positionen.length || json === gespeichert) return
      try {
        r = r ? await command('rechnung.entwurf_aendern', { rechnung_id: r.rechnung_id, ...e } as never) : await command('rechnung.entwurf_anlegen', e as never)
        gespeichert = json
        error = null
      } catch (err) {
        error = err
      }
    })
    return laeuft
  }
  let timer: ReturnType<typeof setTimeout> | undefined
  $effect(() => {
    void JSON.stringify(eingabeVon())
    clearTimeout(timer)
    timer = setTimeout(sichern, 400)
    return () => clearTimeout(timer)
  })

  // ---- issuing and sending ----
  let frage = $state<'senden' | 'ausstellen' | null>(null)
  let offen = $state(false)
  const kundeJetzt = $derived(kunden.find((k) => k.geschaeftspartner_id === kunde))
  const mail = $derived(angaben?.mail_konfiguriert ?? true)
  async function bereit() {
    clearTimeout(timer)
    await sichern()
    if (error) throw error
    if (!r) throw new Error(t('re.editor.leer'))
  }
  function fragen(was: 'senden' | 'ausstellen') {
    frage = was
    offen = true
  }
  async function ausstellen() {
    await bereit()
    // Anzahlungen of this Kunde received and not settled: the answer "gehört nicht dazu" (D-262).
    const unrelated = art === 'rechnung' && !!r!.unsettled_anzahlungen?.length
    const a = await command('rechnung.ausstellen', { rechnung_id: r!.rechnung_id, unrelated_anzahlungen: unrelated || undefined }, { idempotencyKey: `ausstellen-${r!.rechnung_id}` })
    let w: Warnung[] = a.warnungen ?? []
    if (frage === 'senden') {
      try {
        const s = await command('rechnung.senden', { rechnung_id: r!.rechnung_id })
        toast(t(s.zustand === 'nicht_zugestellt' ? 're.nicht_zugestellt' : 're.gesendet', { nr: a.nummer ?? '' }))
      } catch (err) {
        // Issued anyway: the Rechnung opens and shows why it was not sent.
        w = [...w, { code: 'senden', text: err instanceof Error ? err.message : String(err) }]
      }
    } else toast(t('re.ausgestellt', { nr: a.nummer ?? '' }))
    hinweis.warnungen = w
    go(`/einnahmen/rechnungen/${r!.rechnung_id}`)
    fertig?.()
  }
  async function speichern() {
    try {
      await bereit()
      toast(t('re.entwurf.gespeichert'))
      go(close)
    } catch (err) {
      error = err
    }
  }
  async function loeschen() {
    try {
      clearTimeout(timer)
      await laeuft
      if (r) await command('rechnung.entwurf_loeschen', { rechnung_id: r.rechnung_id })
      toast(t('re.entwurf.geloescht'))
      go(close)
    } catch (err) {
      error = err
    }
  }
  const titel = $derived(r?.art === 'storno' ? t('re.editor.storno') : r?.art === 'korrektur' ? t('re.editor.korrektur') : r?.art === 'berichtigung' ? t('re.editor.berichtigung') : art !== 'rechnung' ? t(`re.art.${art}`) : t('re.neu'))
</script>

<Sheet title={titel} sub={t('re.nummer_spaeter')} {close} {trail} wide>
  <div class="neben">
    <form class="links" onsubmit={(e) => e.preventDefault()}>
      <label class="field">
        <span>{t('re.kunde')}</span>
        <select bind:value={kunde} required aria-label={t('re.kunde')}>
          <option value="" disabled>{t('re.kunde.waehlen')}</option>
          {#each kunden as k (k.geschaeftspartner_id)}<option value={k.geschaeftspartner_id}>{k.name}</option>{/each}
        </select>
      </label>
      {#if !kunden.length}<p class="quiet small"><a href="#/einnahmen/kunden/neu">{t('gp.neu.kunde')}</a></p>{/if}
      {#if eigeneArt}
        <label class="field">
          <span>{t('re.art')}</span>
          <select bind:value={art} aria-label={t('re.art')} data-testid="art">
            <option value="rechnung">{t('re.art.rechnung')}</option>
            <option value="anzahlung">{t('re.art.anzahlung')}</option>
            <option value="schluss">{t('re.art.schluss')}</option>
          </select>
        </label>
      {/if}
      {#if art === 'schluss'}
        <fieldset class="positionen" data-testid="anzahlungen">
          <legend>{t('re.anzahlungen')}</legend>
          {#each offeneAnz as a (a.rechnung_id)}
            <label class="check"><input type="checkbox" value={a.rechnung_id} bind:group={anzahlungen} /><span>{t('re.anzahlungen.erhalten', { nr: a.nummer ?? '', betrag: geld(cent(String(a.brutto)) !== null && cent(String(a.offen)) !== null ? cent(String(a.brutto))! - cent(String(a.offen))! : 0) })}</span></label>
          {:else}
            <p class="quiet small">{t('re.anzahlungen.keine')}</p>
          {/each}
        </fieldset>
      {/if}
      <fieldset class="positionen">
        <legend>{t('re.positionen')}</legend>
        {#each zeilen as z, i (i)}
          <div class="posline">
            <label><span class="sr">{t('re.produkt', { n: i + 1 })}</span>
              <select value={z.produkt_id} onchange={(e) => waehle(z, e.currentTarget.value)} oninput={(e) => waehle(z, e.currentTarget.value)} aria-label={t('re.produkt', { n: i + 1 })}>
                <option value={FREI}>{t('re.freie_zeile')}</option>
                {#each produkte as p (p.produkt_id)}<option value={p.produkt_id}>{p.name}</option>{/each}
              </select>
            </label>
            <label><span class="sr">{t('re.menge', { n: i + 1 })}</span><input inputmode="decimal" bind:value={z.menge} aria-label={t('re.menge', { n: i + 1 })} /></label>
            <span class="betrag">{geld((cent(z.preis) ?? 0) * (Number(String(z.menge).replace(',', '.')) || 0))}</span>
            <button type="button" class="icon-btn" disabled={zeilen.length < 2} onclick={() => zeilen.splice(i, 1)} aria-label={t('re.zeile.weg', { n: i + 1 })}><Icon name="close" size={16} /></button>
          </div>
          {#if !z.produkt_id}
            <div class="paar frei">
              <label class="field"><span>{t('re.bezeichnung')}</span><input bind:value={z.bezeichnung} autocomplete="off" /></label>
              <label class="field"><span>{t('re.preis')}</span><input inputmode="decimal" bind:value={z.preis} placeholder="0,00" /></label>
              <label class="field"><span>{t('pr.einheit')}</span><input bind:value={z.einheit} autocomplete="off" placeholder={t('pr.einheit.beispiel')} /></label>
              <label class="field"><span>{t('pr.kategorie')}</span>
                <select bind:value={z.kategorie}><option value="">{t('re.kategorie.regel')}</option>{#each kats as k (k.schluessel)}<option value={k.schluessel}>{k.satz}</option>{/each}</select>
              </label>
            </div>
          {:else if fragtKategorie || wahl[i] !== undefined}
            <label class="field frei"><span>{t('pr.kategorie')}</span>
              <select value={wahl[i] ?? ''} onchange={(e) => (wahl[i] = e.currentTarget.value)}><option value="">{t('re.kategorie.regel')}</option>{#each kats as k (k.schluessel)}<option value={k.schluessel}>{k.satz}</option>{/each}</select>
            </label>
          {/if}
        {/each}
        <div><button type="button" class="link-btn" onclick={() => zeilen.push({ produkt_id: FREI, bezeichnung: '', menge: '1', einheit: '', preis: '', kategorie: '' })}>{t('re.zeile.neu')}</button></div>
      </fieldset>
      <label class="check"><input type="checkbox" bind:checked={zeitraum} /><span>{t('re.zeitraum')}</span></label>
      {#if zeitraum}
        <div class="paar">
          <label class="field"><span>{t('re.von')}</span><input type="date" bind:value={von} /></label>
          <label class="field"><span>{t('re.bis')}</span><input type="date" bind:value={bis} min={von} /></label>
        </div>
        <label class="check"><input type="checkbox" bind:checked={teil} /><span>{t('re.teilleistungen')}</span></label>
      {/if}
      <div class="paar">
        {#if !zeitraum && !(art === 'anzahlung' && nichtVereinbart)}<label class="field"><span>{t(art === 'anzahlung' ? 're.leistung.voraussichtlich' : 're.leistungsdatum')}</span><input type="date" bind:value={leistungsdatum} /></label>{/if}
        <label class="field"><span>{t('re.ziel')}</span><input type="number" min="0" bind:value={ziel} placeholder={String(kundeJetzt?.zahlungsziel_tage ?? angaben?.zahlungsziel_tage ?? 14)} /></label>
      </div>
      {#if art === 'anzahlung' && !zeitraum}<label class="check"><input type="checkbox" bind:checked={nichtVereinbart} /><span>{t('re.leistung.nicht_vereinbart')}</span></label>{/if}
      {#if art === 'anzahlung'}<label class="field"><span>{t('re.anzahlung.erhalten_am')}</span><input type="date" bind:value={erhalten} max={heute()} data-testid="erhalten-am" /></label>{/if}
      <label class="check"><input type="checkbox" bind:checked={termin} /><span>{t('re.termin')}</span></label>
      <label class="field"><span>{t('re.text')}</span><textarea class="md" rows="6" bind:value={text} spellcheck="false"></textarea></label>
      <p class="quiet small">{t('re.text.hilfe')}</p>
      {#if r?.positionen.length}
        <ul class="behandlung quiet small">{#each r.positionen as p (p.pos)}<li>{p.bezeichnung}: {p.behandlung}</li>{/each}</ul>
      {/if}
      {#if r?.fehlend.length}
        <div class="note" data-testid="fehlend"><p><strong>{t('re.fehlend')}</strong></p><ul>{#each r.fehlend as f (f.feld)}<li>{f.text}</li>{/each}</ul></div>
      {/if}
      {#if r?.hinweise.some((h) => h.code === 'e_rechnung_zustimmung')}<p class="note">{r.hinweise.find((h) => h.code === 'e_rechnung_zustimmung')!.text}</p>{/if}
      <Warnungen {warnungen} />
      <Refusal {error} />
    </form>
    <div class="rechts">
      {#if r}<Seite {r} logo={bildLogo} />{:else}<p class="quiet">{t('re.editor.leer')}</p>{/if}
      <p class="quiet small">{t('re.vorschau')}</p>
    </div>
  </div>
  {#snippet foot()}
    {#if r}<button type="button" class="btn weg" onclick={loeschen}>{t('re.entwurf.loeschen')}</button>{/if}
    <button type="button" class="btn" onclick={speichern}>{t('re.entwurf.speichern')}</button>
    <button type="button" class="btn" disabled={!r || !!r.fehlend.length} onclick={() => fragen('ausstellen')}>{t('re.nur_ausstellen')}</button>
    {#if mail}<button type="button" class="btn primary" disabled={!r || !!r.fehlend.length} onclick={() => fragen('senden')}>{t('re.ausstellen_senden')}</button>{:else}<span class="quiet small" data-testid="ohne-mail">{t('re.ohne_mail')}</span>{/if}
  {/snippet}
</Sheet>

<Confirm bind:open={offen} title={t(frage === 'senden' ? 're.frage.senden' : 're.frage.ausstellen')} action={t(frage === 'senden' ? 're.ausstellen_senden' : 're.nur_ausstellen')} onconfirm={ausstellen}>
  <p>{t('re.frage.satz')}</p>
  {#if art === 'rechnung' && r?.unsettled_anzahlungen?.length}
    <div class="note" data-testid="anzahlung-frage">
      <p><strong>{t('re.anzahlung.frage', { nr: r.unsettled_anzahlungen.join(', ') })}</strong></p>
      <p>{t('re.anzahlung.frage.nein')}</p>
      <button type="button" class="link-btn" onclick={() => ((art = 'schluss'), (offen = false))}>{t('re.anzahlung.frage.ja')}</button>
    </div>
  {/if}
  {#if frage === 'senden'}<p>{t('re.frage.an', { kunde: kundeJetzt?.name ?? '', an: kundeJetzt?.email_rechnung ?? '–', format: 'PDF' })}</p>{/if}
</Confirm>

<style>
  .positionen {
    border: 0;
    padding: 0;
    margin: 0 0 var(--s4);
    min-width: 0;
  }
  .positionen legend {
    font-size: var(--fs-sm);
    font-weight: var(--fw-semibold);
    padding: 0;
    margin-bottom: var(--s1);
  }
  .frei {
    margin: 0 0 var(--s3);
    padding-left: var(--s3);
    border-left: 2px solid var(--line, #ddd);
  }
  .behandlung {
    padding-left: var(--s4);
  }
  .weg {
    margin-right: auto;
  }
</style>
