<script lang="ts">
  import Glosse from '../lib/Glosse.svelte'
  // One Rechnung (`#/einnahmen/rechnungen/<id>`). An Entwurf opens in the editor. An issued one
  // shows its facts, delivery and next step beside its page: download, send (after a confirmation
  // that names Kunde, address and format), mark as sent elsewhere, record a payment on its
  // Offener Posten, and Storno- or Korrekturrechnung. It is never edited.
  import { command, query, datei, type Warnung } from '../lib/api'
  import { t, datum } from '../lib/i18n.svelte'
  import { go } from '../lib/router.svelte'
  import { toast } from '../lib/toast.svelte'
  import { geld } from '../lib/buch'
  import { speichern } from '../lib/liste'
  import { heute } from '../lib/mandant'
  import { hinweis, logo, punkt, WEGE, type Rechnung, type Rechnungsangaben } from '../lib/einnahmen.svelte'
  import type { Key } from '../lib/strings'
  import Sheet from '../lib/Sheet.svelte'
  import Confirm from '../lib/Confirm.svelte'
  import Refusal from '../lib/Refusal.svelte'
  import Warnungen from '../lib/Warnungen.svelte'
  import Naechster from '../lib/Naechster.svelte'
  import Seite from '../lib/Seite.svelte'
  import Icon from '../lib/Icon.svelte'
  import RechnungEditor from './RechnungEditor.svelte'

  let { id, close, trail }: { id: string; close: string; trail: [string, string][] } = $props()

  let r = $state<Rechnung | null>(null)
  let angaben = $state<Rechnungsangaben | null>(null)
  let bildLogo = $state<string | null>(null)
  let error = $state<unknown>(null)
  let warnungen = $state<Warnung[]>(hinweis.warnungen)
  hinweis.warnungen = []
  const laden = () =>
    query('rechnung.lesen', { rechnung_id: id }).then(
      (x) => (r = x),
      (e) => (error = e),
    )
  laden()
  query('rechnungsangaben.lesen', {}).then(
    async (a) => ((angaben = a), (bildLogo = await logo(a.logo))),
    () => {},
  )

  const zustellung = $derived(r?.zustellungen.at(-1))
  const versendbar = $derived(!!r && ['ausgestellt', 'nicht_zugestellt', 'gesendet', 'ueberfaellig'].includes(r.zustand) && r.art !== 'storno')
  const folgbar = $derived(!!r && r.art !== 'storno' && !r.storniert_durch && !r.korrigiert_durch && !['storniert', 'abgerechnet'].includes(r.zustand))

  async function herunterladen() {
    error = null
    try {
      const a = await query('rechnung.ausgeben', { rechnung_id: id })
      for (const d of a.dateien) speichern(await datei(`/v1/dateien/${d.hash}`), d.name)
    } catch (e) {
      error = e
    }
  }
  // A PDF Rechnung as XRechnung: the same Rechnung, or, where an e-invoice was due, its Berichtigung.
  let alsERechnung = $state(false)
  async function xml() {
    error = null
    try {
      const x = await query('rechnung.xml_kopie', { rechnung_id: id })
      speichern(new Blob([x.inhalt], { type: x.medientyp }), x.name)
    } catch (e) {
      error = e
      alsERechnung = e instanceof Error && 'next_step' in e && String((e as { next_step?: string }).next_step ?? '').startsWith('Als E-Rechnung berichtigen')
    }
  }
  async function berichtigen() {
    const n = await command('rechnung.als_e_rechnung_berichtigen', { rechnung_id: id })
    toast(t('re.als_e_rechnung.angelegt'))
    go(`/einnahmen/rechnungen/${n.rechnung_id}`)
  }
  let senden = $state(false)
  async function sendenJetzt() {
    const s = await command('rechnung.senden', { rechnung_id: id })
    toast(t(s.zustand === 'nicht_zugestellt' ? 're.nicht_zugestellt' : 're.gesendet', { nr: r?.nummer ?? '' }))
    await laden()
  }
  let markieren = $state(false)
  const m = $state({ datum: heute(), weg: 'post' as (typeof WEGE)[number] })
  async function markierenJetzt() {
    await command('rechnung.als_gesendet_markieren', { rechnung_id: id, datum: m.datum, weg: m.weg })
    toast(t('re.markiert'))
    await laden()
  }
  // Storno and Korrektur ask the one question "Warum wird die Rechnung storniert?"; the instance
  // decides what the reason means and refuses the reasons that need advice, with the next step.
  // Storno: five reasons in plain words, each with its effect on the Voranmeldung (prototype
  // c961a49); "Nur Angaben sind falsch" leads to the correcting document, a wrong tax asks
  // whether it was too high or too low.
  const GRUENDE = ['entgelt_geaendert', 'neu_ausstellen', 'angaben_falsch', 'steuer_zu_niedrig', 'steuer_zu_hoch', 'unberechtigter_steuerausweis'] as const
  type Grund = (typeof GRUENDE)[number]
  const STORNO = ['preis', 'steuer', 'nicht', 'angaben', 'neu'] as const
  type Storno = (typeof STORNO)[number]
  let folgeArt = $state<'storno' | 'korrektur' | null>(null)
  let fragen = $state(false)
  const g = $state({ grund: 'entgelt_geaendert' as Grund, storno: '' as Storno | '', steuer: '' as '' | 'hoch' | 'niedrig', datum: heute(), unternehmer: true, aufwand: '7650' })
  // § 14c UStG: a tax shown too high is corrected, a tax shown without right is reversed.
  const gruende = $derived(GRUENDE.filter((x) => x !== 'unberechtigter_steuerausweis'))
  $effect(() => {
    if (folgeArt !== 'storno') return
    const m: Record<Storno, Grund> = { preis: 'entgelt_geaendert', steuer: g.steuer === 'niedrig' ? 'steuer_zu_niedrig' : 'steuer_zu_hoch', nicht: 'unberechtigter_steuerausweis', angaben: 'angaben_falsch', neu: 'neu_ausstellen' }
    if (g.storno) g.grund = m[g.storno]
  })
  const bereit = $derived(folgeArt !== 'storno' || (!!g.storno && (g.storno !== 'steuer' || !!g.steuer)))
  function folge(art: 'storno' | 'korrektur') {
    folgeArt = art
    g.grund = 'entgelt_geaendert'
    g.storno = ''
    g.steuer = ''
    fragen = true
  }
  async function folgeJetzt() {
    const mitDatum = g.grund === 'entgelt_geaendert' || g.grund === 'steuer_zu_hoch'
    const p = { rechnung_id: id, grund: g.grund, datum: mitDatum ? g.datum : undefined, empfaenger_unternehmer: g.grund === 'steuer_zu_hoch' ? g.unternehmer : undefined, aufwandskonto: g.grund === 'unberechtigter_steuerausweis' ? g.aufwand : undefined }
    // A wrong tax and wrong details are corrected by a correcting document, the rest is reversed.
    const korrektur = ['angaben_falsch', 'steuer_zu_niedrig', 'steuer_zu_hoch'].includes(g.grund) || folgeArt === 'korrektur'
    const n = korrektur ? await command('rechnung.korrigieren', p) : await command('rechnung.stornieren', p)
    toast(t(korrektur ? 're.korrektur.angelegt' : 're.storno.angelegt'))
    go(`/einnahmen/rechnungen/${n.rechnung_id}`)
  }
  const quelle = $derived(r ? (r.eigene_nummer ? (r.quelle && r.quelle !== 'hochgeladen' ? r.quelle : t('re.quelle.hochgeladen')) : t('re.quelle.decuma')) : '')
</script>

{#if r?.zustand === 'entwurf'}
  <RechnungEditor entwurf={r} {close} {trail} fertig={() => ((warnungen = hinweis.warnungen), (hinweis.warnungen = []), laden())} />
{:else}
  <Sheet title={r?.nummer ?? t('re.titel')} sub={r && r.art !== 'rechnung' ? t(`re.art.${r.art}` as Key) : undefined} {close} {trail} wide>
    {#snippet kopf()}
      {#if r}<span class="status {punkt(r.zustand)}" data-testid="zustand"><Glosse text={t(`re.zustand.${r.zustand}` as Key)} /></span><span class="hero-betrag" data-testid="brutto">{geld(r.summen.brutto)}</span>{/if}
    {/snippet}
    {#if r}
      <div class="neben schmal-links">
        <div class="links">
          <dl class="kv">
            <div><dt>{t('re.kunde')}</dt><dd><a href={'#/einnahmen/kunden/' + r.kunde.geschaeftspartner_id}>{r.kunde.name}</a></dd></div>
            <div><dt>{t('re.datum')}</dt><dd>{datum(r.rechnungsdatum)}</dd></div>
            {#if r.faellig_am}<div><dt>{t('re.faellig')}</dt><dd>{datum(r.faellig_am)}</dd></div>{/if}
            <div><dt>{t('re.offen')}</dt><dd class="betrag" data-testid="offen">{geld(r.offen)}</dd></div>
            <div><dt>{t('re.quelle')}</dt><dd>{quelle}</dd></div>
            <div><dt>{t('re.format')}</dt><dd data-testid="format">{t(`re.format.${r.format ?? 'pdf'}` as Key)}</dd></div>
            {#if r.grund}<div><dt>{t('re.grund')}</dt><dd>{t(`re.grund.${r.grund}` as Key)}{r.wirksam_am ? ` · ${datum(r.wirksam_am)}` : ''}</dd></div>{/if}
            {#if zustellung}
              <div><dt>{t('re.zustellung')}</dt><dd data-testid="zustellung">{t(`re.weg.${zustellung.weg}` as Key)} · <span class="status {punkt(zustellung.zustand)}">{t(`re.zustellung.${zustellung.zustand}` as Key)}</span>{zustellung.grund ? ` · ${zustellung.grund}` : ''}{zustellung.an ? ` · ${zustellung.an}` : ''}</dd></div>
            {/if}
            {#if r.storno_von}<div><dt>{t('re.storno_von')}</dt><dd><a href={'#/einnahmen/rechnungen/' + r.storno_von}>{t('re.original')}</a></dd></div>{/if}
            {#if r.korrektur_von}<div><dt>{t('re.korrektur_von')}</dt><dd><a href={'#/einnahmen/rechnungen/' + r.korrektur_von}>{t('re.original')}</a></dd></div>{/if}
            {#if r.storniert_durch}<div><dt>{t('re.storniert_durch')}</dt><dd><a href={'#/einnahmen/rechnungen/' + r.storniert_durch}>{t('re.art.storno')}</a></dd></div>{/if}
            {#if r.korrigiert_durch}<div><dt>{t('re.korrigiert_durch')}</dt><dd><a href={'#/einnahmen/rechnungen/' + r.korrigiert_durch}>{t('re.art.korrektur')}</a></dd></div>{/if}
            {#if r.abgerechnet_durch}<div><dt>{t('re.abgerechnet_durch')}</dt><dd><a href={'#/einnahmen/rechnungen/' + r.abgerechnet_durch}>{t('re.art.schluss')}</a></dd></div>{/if}
            {#if r.buchung_id}<div><dt>{t('op.buchung')}</dt><dd><a href={'#/auswertungen/journal/' + r.buchung_id}>{t('re.zur_buchung')}</a></dd></div>{/if}
          </dl>
          {#if r.naechster_schritt.code !== 'keiner'}
            <Naechster text={r.naechster_schritt.text} attn={['zustellung_pruefen', 'mahnen'].includes(r.naechster_schritt.code)} action={r.naechster_schritt.code === 'mahnen' ? t('re.zum_mahnfall') : undefined} href={r.naechster_schritt.code === 'mahnen' ? '#/einnahmen/mahnungen/' + r.rechnung_id : undefined} />
          {/if}
          <Warnungen {warnungen} />
          <Refusal {error} />
          {#if alsERechnung || (r.posten_id && Number(r.offen) > 0)}
            <div class="actions left">
              {#if alsERechnung}<button type="button" class="btn primary" data-testid="als-e-rechnung" onclick={berichtigen}>{t('re.als_e_rechnung')}</button>{/if}
              {#if r.posten_id && Number(r.offen) > 0}<a class="btn" href={'#/auswertungen/offene-posten/' + r.posten_id}>{t('op.erfassen')}</a>{/if}
            </div>
          {/if}
          {#if versendbar}
            <div class="actions left">
              {#if angaben?.mail_konfiguriert === false}
                <p class="quiet small" data-testid="ohne-mail">{t('re.ohne_mail')}</p>
              {:else}
                <button type="button" class="btn primary" onclick={() => (senden = true)}>{t(r.zustand === 'ausgestellt' ? 're.senden' : 're.erneut_senden')}</button>
              {/if}
              <button type="button" class="btn" onclick={() => (markieren = true)}>{t('re.markieren')}</button>
            </div>
          {/if}
          {#if folgbar}
            <div class="actions left">
              <button type="button" class="btn" onclick={() => folge('storno')}>{t('re.storno')}</button>
              {#if r.art !== 'anzahlung' && r.art !== 'schluss'}<button type="button" class="btn" onclick={() => folge('korrektur')}>{t('re.korrektur')}</button>{/if}
            </div>
          {/if}
        </div>
        <div class="rechts">
          <!-- the files above the page they show (prototype): PDF, and the XRechnung of a PDF Rechnung -->
          <div class="actions left">
            <button type="button" class="btn" onclick={herunterladen}><Icon name="runterladen" size={18} />{t(r.format === 'xrechnung' ? 're.dateien' : 're.pdf')}</button>
            {#if r.format === 'pdf' && r.art === 'rechnung'}<button type="button" class="btn" data-testid="xml-kopie" onclick={xml}><Icon name="runterladen" size={18} />{t('re.xml')}</button>{/if}
          </div>
          <Seite {r} logo={bildLogo} />
        </div>
      </div>
    {:else}
      <Refusal {error} />
    {/if}
  </Sheet>

  <Confirm bind:open={senden} title={t('re.frage.nur_senden')} action={t('re.senden')} onconfirm={sendenJetzt}>
    <p>{t('re.frage.an', { kunde: r?.kunde.name ?? '', an: r?.kunde.email_rechnung ?? '–', format: 'PDF' })}</p>
  </Confirm>
  <Confirm bind:open={fragen} title={t('re.grund.frage')} action={t(folgeArt === 'korrektur' || ['angaben', 'steuer'].includes(g.storno) ? 're.korrektur' : 're.storno')} disabled={!bereit} onconfirm={folgeJetzt}>
    <fieldset class="gruende">
      <legend class="sr">{t('re.grund.frage')}</legend>
      {#if folgeArt === 'storno'}
        {#each STORNO as x (x)}<label class="check"><input type="radio" name="grund" value={x} bind:group={g.storno} /><span>{t(`sg.${x}` as Key)}<br /><span class="quiet small">{t(`sg.${x}.l` as Key)}</span></span></label>{/each}
      {:else}
        {#each gruende as x (x)}<label class="check"><input type="radio" name="grund" value={x} bind:group={g.grund} /><span>{t(`re.grund.${x}` as Key)}</span></label>{/each}
      {/if}
    </fieldset>
    {#if folgeArt === 'storno'}<p class="quiet small">{t('sg.pflicht')}</p>{/if}
    {#if g.storno === 'steuer'}
      <fieldset class="gruende">
        <legend>{t('sg.steuer.wie')}</legend>
        {#each ['hoch', 'niedrig'] as const as x (x)}<label class="check"><input type="radio" name="steuer" value={x} bind:group={g.steuer} /><span>{t(`sg.steuer.${x}`)}</span></label>{/each}
      </fieldset>
    {/if}
    {#if bereit && g.grund === 'entgelt_geaendert'}<label class="field"><span>{t('re.grund.datum')}</span><input type="date" bind:value={g.datum} required /></label>{/if}
    {#if bereit && g.grund === 'unberechtigter_steuerausweis'}
      <label class="field"><span>{t('re.grund.aufwand')}</span><select bind:value={g.aufwand}>{#each ['7650', '6300'] as k (k)}<option value={k}>{t(`re.grund.aufwand.${k}` as Key)}</option>{/each}</select></label>
    {/if}
    {#if bereit && g.grund === 'steuer_zu_hoch'}
      <label class="field"><span>{t('re.grund.zugang')}</span><input type="date" bind:value={g.datum} required /></label>
      <label class="check"><input type="checkbox" bind:checked={g.unternehmer} /><span>{t('re.grund.unternehmer')}</span></label>
    {/if}
  </Confirm>
  <Confirm bind:open={markieren} title={t('re.markieren')} action={t('re.markieren')} onconfirm={markierenJetzt}>
    <label class="field"><span>{t('re.markieren.datum')}</span><input type="date" bind:value={m.datum} max={heute()} required /></label>
    <label class="field"><span>{t('re.markieren.weg')}</span><select bind:value={m.weg}>{#each WEGE as w (w)}<option value={w}>{t(`re.weg.${w}` as Key)}</option>{/each}</select></label>
  </Confirm>
{/if}

<style>
  .gruende {
    border: 0;
    padding: 0;
    margin: 0 0 var(--s3);
    display: grid;
    gap: var(--s2);
  }
  .rechts > .actions {
    margin-bottom: var(--s3);
  }
</style>
