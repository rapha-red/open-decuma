<script lang="ts">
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
  const folgbar = $derived(!!r && r.art !== 'storno' && !r.storniert_durch && !r.korrigiert_durch && r.zustand !== 'storniert')

  async function herunterladen() {
    error = null
    try {
      const a = await query('rechnung.ausgeben', { rechnung_id: id })
      for (const d of a.dateien) speichern(await datei(`/v1/dateien/${d.hash}`), d.name)
    } catch (e) {
      error = e
    }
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
  const GRUENDE = ['entgelt_geaendert', 'neu_ausstellen', 'angaben_falsch', 'steuer_zu_niedrig', 'steuer_zu_hoch', 'unberechtigter_steuerausweis'] as const
  type Grund = (typeof GRUENDE)[number]
  let folgeArt = $state<'storno' | 'korrektur' | null>(null)
  let fragen = $state(false)
  const g = $state({ grund: 'entgelt_geaendert' as Grund, datum: heute(), unternehmer: true, aufwand: '7650' })
  // § 14c UStG: a tax shown too high is corrected, a tax shown without right is reversed.
  const gruende = $derived(
    GRUENDE.filter((x) => (folgeArt === 'korrektur' ? x !== 'unberechtigter_steuerausweis' : !['angaben_falsch', 'steuer_zu_niedrig', 'steuer_zu_hoch'].includes(x))),
  )
  function folge(art: 'storno' | 'korrektur') {
    folgeArt = art
    g.grund = 'entgelt_geaendert'
    fragen = true
  }
  async function folgeJetzt() {
    const mitDatum = g.grund === 'entgelt_geaendert' || g.grund === 'steuer_zu_hoch'
    const p = { rechnung_id: id, grund: g.grund, datum: mitDatum ? g.datum : undefined, empfaenger_unternehmer: g.grund === 'steuer_zu_hoch' ? g.unternehmer : undefined, aufwandskonto: g.grund === 'unberechtigter_steuerausweis' ? g.aufwand : undefined }
    const n = folgeArt === 'storno' ? await command('rechnung.stornieren', p) : await command('rechnung.korrigieren', p)
    toast(t(folgeArt === 'storno' ? 're.storno.angelegt' : 're.korrektur.angelegt'))
    go(`/einnahmen/rechnungen/${n.rechnung_id}`)
  }
  const quelle = $derived(r ? (r.eigene_nummer ? (r.quelle && r.quelle !== 'hochgeladen' ? r.quelle : t('re.quelle.hochgeladen')) : t('re.quelle.decuma')) : '')
</script>

{#if r?.zustand === 'entwurf'}
  <RechnungEditor entwurf={r} {close} {trail} fertig={() => ((warnungen = hinweis.warnungen), (hinweis.warnungen = []), laden())} />
{:else}
  <Sheet title={r?.nummer ?? t('re.titel')} sub={r && r.art !== 'rechnung' ? t(`re.art.${r.art}` as Key) : undefined} {close} {trail} wide>
    {#if r}
      <div class="neben schmal-links">
        <div class="links">
          <p class="hero-betrag" data-testid="brutto">{geld(r.summen.brutto)}</p>
          <p><span class="status {punkt(r.zustand)}" data-testid="zustand">{t(`re.zustand.${r.zustand}` as Key)}</span></p>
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
            {#if r.buchung_id}<div><dt>{t('op.buchung')}</dt><dd><a href={'#/auswertungen/journal/' + r.buchung_id}>{t('re.zur_buchung')}</a></dd></div>{/if}
          </dl>
          {#if r.naechster_schritt.code !== 'keiner'}
            <Naechster text={r.naechster_schritt.text} attn={['zustellung_pruefen', 'mahnen'].includes(r.naechster_schritt.code)} action={r.naechster_schritt.code === 'mahnen' ? t('re.zum_mahnfall') : undefined} href={r.naechster_schritt.code === 'mahnen' ? '#/einnahmen/mahnungen/' + r.rechnung_id : undefined} />
          {/if}
          <Warnungen {warnungen} />
          <Refusal {error} />
          <div class="actions left">
            <button type="button" class="btn" onclick={herunterladen}><Icon name="runterladen" size={18} />{t(r.format === 'xrechnung' ? 're.dateien' : 're.pdf')}</button>
            {#if r.posten_id && Number(r.offen) > 0}<a class="btn" href={'#/auswertungen/offene-posten/' + r.posten_id}>{t('op.erfassen')}</a>{/if}
          </div>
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
              <button type="button" class="btn" onclick={() => folge('korrektur')}>{t('re.korrektur')}</button>
            </div>
          {/if}
        </div>
        <div class="rechts">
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
  <Confirm bind:open={fragen} title={t('re.grund.frage')} action={t(folgeArt === 'storno' ? 're.storno' : 're.korrektur')} onconfirm={folgeJetzt}>
    <fieldset class="gruende">
      <legend class="sr">{t('re.grund.frage')}</legend>
      {#each gruende as x (x)}<label class="check"><input type="radio" name="grund" value={x} bind:group={g.grund} /><span>{t(`re.grund.${x}` as Key)}</span></label>{/each}
    </fieldset>
    {#if g.grund === 'entgelt_geaendert'}<label class="field"><span>{t('re.grund.datum')}</span><input type="date" bind:value={g.datum} required /></label>{/if}
    {#if g.grund === 'unberechtigter_steuerausweis'}
      <label class="field"><span>{t('re.grund.aufwand')}</span><select bind:value={g.aufwand}>{#each ['7650', '6300'] as k (k)}<option value={k}>{t(`re.grund.aufwand.${k}` as Key)}</option>{/each}</select></label>
    {/if}
    {#if g.grund === 'steuer_zu_hoch'}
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
</style>
