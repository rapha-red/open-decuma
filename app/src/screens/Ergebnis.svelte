<script lang="ts">
  import Glosse from '../lib/Glosse.svelte'
  // One result card of the scanning view: "erhalten", then either the read fields (Aussteller,
  // Belegdatum, Betrag brutto, Kategorie), each "gelesen" or "bitte prüfen", with "Wie bezahlt?"
  // and "Passt, buchen" once no field needs a look; or, without a reading, "Der Beleg liegt im
  // Eingang" with "Erfassen". A duplicate is a card of its own.
  import { command } from '../lib/api'
  import { privat, zaehlen } from '../lib/app.svelte'
  import { t } from '../lib/i18n.svelte'
  import { href } from '../lib/router.svelte'
  import { toast } from '../lib/toast.svelte'
  import { tip } from '../lib/tip'
  import { kategorien, cent, geld, eingabe, dezimal, fragtErhalten, type Bezahlt, type Feld, type Kategorie } from '../lib/buch'
  import { trotzdem, type Karte } from '../lib/belege.svelte'
  import type { Key } from '../lib/strings'
  import Refusal from '../lib/Refusal.svelte'
  import WieBezahlt from '../lib/WieBezahlt.svelte'
  import { weitereAngaben } from '../lib/Zeilen.svelte'
  import Warnungen from '../lib/Warnungen.svelte'

  let { karte }: { karte: Karte } = $props()
  const e = $derived(karte.ergebnis)
  const gelesen = $derived(e?.belegdaten?.felder ?? null)
  // With "ablehnen" the answer names the existing Beleg and nothing was created.
  const abgelehnt = $derived(!!e && !e.dublette_von && !!karte.warnungen?.some((w) => w.code === 'dublette'))
  const hier = '/startseite/scannen'

  type Name = 'aussteller' | 'belegdatum' | 'brutto' | 'kategorie'
  const feld = (n: Name): Feld<string> | undefined => {
    const f = gelesen as Record<string, Feld<string> | undefined> | null
    if (n === 'kategorie') return (gelesen?.zeilen?.[0]?.kategorie as Feld<string> | undefined) ?? undefined
    return f?.[n]
  }
  // What the person typed or confirmed, per field; a field to check needs "Stimmt" or a value.
  const werte = $state<Record<Name, string>>({ aussteller: '', belegdatum: '', brutto: '', kategorie: '' })
  const bestaetigt = $state<Record<Name, boolean>>({ aussteller: false, belegdatum: false, brutto: false, kategorie: false })
  let liste = $state<Kategorie[]>([])
  let bezahlt = $state<Bezahlt>('noch_offen')
  // Not one of the four card fields, but it decides the Meldezeitraum of most keys: asked here.
  let leistungsdatum = $state('')
  // Asked only when the refusal names it.
  let erhalten = $state('')
  let error = $state<unknown>(null)
  let busy = $state(false)
  let nach = $state<{ warnings?: { code: string; text: string }[] } | null>(null)

  $effect(() => {
    if (!gelesen) return
    for (const n of ['aussteller', 'belegdatum', 'kategorie'] as Name[]) werte[n] = String(feld(n)?.wert ?? '')
    werte.brutto = eingabe(cent(String(feld('brutto')?.wert ?? '')))
    leistungsdatum = String(gelesen.leistungsdatum?.wert ?? '')
    kategorien(String(feld('belegdatum')?.wert ?? '') || undefined).then((k) => (liste = k), () => {})
  })
  const NAMEN: Name[] = ['aussteller', 'belegdatum', 'brutto', 'kategorie']
  const offen = $derived(NAMEN.filter((n) => (!feld(n) || feld(n)!.zustand === 'bitte_pruefen') && !bestaetigt[n] && !(werte[n] && werte[n] !== String(feld(n)?.wert ?? ''))))
  const fehlt = $derived(NAMEN.filter((n) => !werte[n]))
  // The warning before "Passt": the typed gross amount differs from the one on the document.
  const weicht = $derived(feld('brutto') && cent(werte.brutto) !== null && cent(werte.brutto) !== cent(String(feld('brutto')!.wert)))
  const katText = (k: string) => liste.find((x) => x.schluessel === k)?.satz ?? k

  // A rate 0 read answers no question on who owes the tax (a platform fee): the instance asks it.
  const satz = (kategorie: string, s: string | undefined) =>
    s != null && Number(s) === 0 && Object.values(liste.find((k) => k.schluessel === kategorie)?.steuerschluessel ?? {}).some((k) => k.startsWith('RC_')) ? undefined : s

  async function buchen() {
    busy = true
    error = null
    try {
      const z = gelesen?.zeilen ?? []
      const brutto = dezimal(cent(werte.brutto)!)
      // One line: the gross amount as typed decides; several lines stay as read.
      const zeilen = z.length > 1
        ? z.map((l: (typeof z)[number]) => ({ category: (l.kategorie?.wert as string) ?? werte.kategorie, netto: l.netto?.wert, steuersatz: satz((l.kategorie?.wert as string) ?? werte.kategorie, l.steuersatz?.wert as string | undefined), steuer: l.steuer?.wert, brutto: l.brutto?.wert }))
        : [{ category: werte.kategorie, steuersatz: satz(werte.kategorie, z[0]?.steuersatz?.wert as string | undefined), brutto }]
      const r = await command('buchung.record', {
        beleg_id: e!.beleg_id,
        case_id: e!.case_id ?? undefined,
        belegdaten: { ...weitereAngaben(gelesen), issuer: werte.aussteller, belegdatum: werte.belegdatum, leistungsdatum: leistungsdatum || undefined, rechnung_erhalten_am: erhalten || undefined, rechnungsnummer: (gelesen?.rechnungsnummer?.wert as string) ?? undefined, brutto, rows: zeilen },
        paid: bezahlt,
      })
      nach = r
      zaehlen()
      if (!r.buchung_id) {
        toast(t('toast.rueckfrage'))
        karte.gebucht = 'rueckfrage'
        return
      }
      karte.gebucht = r.buchung_id
      const id = r.buchung_id
      toast(t('toast.gebucht'), async () => {
        try {
          await command('buchung.storno', { buchung_id: id }, { begruendung: t('rueckgaengig.begruendung') })
          karte.gebucht = null
          nach = null
          zaehlen()
          toast(t('toast.rueckgaengig.ok'))
        } catch (err) {
          error = err
        }
      })
    } catch (err) {
      error = err
    } finally {
      busy = false
    }
  }
</script>

<article class="karte" class:attn={abgelehnt || karte.stand === 'fehler' || karte.stand === 'neu_aufnehmen'} aria-label={karte.name}>
  <div class="rest">
    <h3>{(werte.aussteller || karte.name) + (karte.seiten > 1 ? ` · ${t('scan.seiten', { n: karte.seiten })}` : '')}</h3>
    <span class="status" class:an={karte.stand === 'erhalten'} class:attn={karte.stand === 'fehler' || karte.stand === 'neu_aufnehmen'}>{t(`karte.${karte.gebucht === 'rueckfrage' ? 'rueckfrage' : karte.gebucht ? 'gebucht' : karte.stand}` as Key)}</span>
  </div>

  {#if karte.stand === 'fehler'}
    <Refusal error={karte.error} />
  {:else if karte.stand === 'neu_aufnehmen'}
    <p role="alert">{karte.grund}</p>
    <p class="actions left">
      <button type="button" class="btn" use:tip={t('k3.ungelesen.tip')} onclick={() => trotzdem(karte)}>{t('k3.ungelesen')}</button>
      <button type="button" class="btn" onclick={() => (karte.verworfen = true)}>{t('k3.verwerfen')}</button>
    </p>
  {:else if e && abgelehnt}
    <p>{t('karte.dublette.abgelehnt')}</p>
    <Warnungen warnungen={karte.warnungen} />
    <p class="actions left"><a class="btn" href={href(`/belege/alle/${e.beleg_id}`, { von: hier })}>{t('karte.dublette.ansehen')}</a><a class="link-btn" href="#/eingang/einstellungen">{t('karte.dublette.einstellung')}</a></p>
  {:else if e}
    {#if e.dublette_von}<Warnungen warnungen={karte.warnungen} />{/if}
    {#if !e.case_id || privat()}
      <p>{t('karte.privat')}</p>
      <p><a class="btn" href={href(`/belege/alle/${e.beleg_id}`, { von: hier })}>{t('karte.ansehen')}</a></p>
    {:else if !gelesen}
      <p>{t('karte.ungelesen')}</p>
      <p class="actions left"><a class="btn primary" href={href('/eingang/neu', { beleg: e.beleg_id, vorgang: e.case_id, von: hier })}>{t('karte.erfassen')}</a></p>
    {:else if karte.gebucht}
      <Warnungen warnungen={nach?.warnings} />
      <p class="actions left"><a class="btn" href={href(`${hier}/${e.case_id}`)}>{t('karte.ansehen')}</a></p>
    {:else}
      <div class="felder">
        {#each NAMEN as n (n)}
          {@const f = feld(n)}
          <div class="feldzeile">
            <label class="field" for={`k${karte.id}-${n}`}>
              <span>{t(`beleg.feld.${n}` as Key)} <span class="mark" class:attn={!f || (f.zustand === 'bitte_pruefen' && offen.includes(n))}>{!f ? t('mark.fehlt') : bestaetigt[n] ? t('mark.von_dir') : t(`mark.${f.zustand}` as Key)}</span></span>
              {#if n === 'kategorie'}
                <select id={`k${karte.id}-${n}`} bind:value={werte.kategorie}>
                  <option value="" disabled>{t('erfassen.kategorie.waehlen')}</option>
                  {#each liste as k (k.schluessel)}<option value={k.schluessel}>{k.satz}</option>{/each}
                </select>
              {:else}
                <input id={`k${karte.id}-${n}`} type={n === 'belegdatum' ? 'date' : 'text'} inputmode={n === 'brutto' ? 'decimal' : undefined} bind:value={werte[n]} />
              {/if}
            </label>
            {#if f?.zustand === 'bitte_pruefen' && offen.includes(n)}
              <button type="button" class="btn" onclick={() => (bestaetigt[n] = true)}>{t('karte.stimmt')}<span class="sr"> {t(`beleg.feld.${n}` as Key)}</span></button>
            {/if}
            {#if n === 'brutto' && weicht}
              <p class="note" data-code="amount_differs_from_beleg">{t('warnung.betrag_weicht', { gelesen: geld(String(f!.wert)), eingegeben: geld(cent(werte.brutto)) })}</p>
            {/if}
            {#if n === 'kategorie' && werte.kategorie && f?.wert && f.wert !== werte.kategorie}<p class="quiet">{t('mark.gelesen_war', { wert: katText(String(f.wert)) })}</p>{/if}
          </div>
        {/each}
        {#if !gelesen.leistungsdatum || gelesen.leistungsdatum.zustand === 'bitte_pruefen'}
          <label class="field"><span><Glosse text={t('beleg.feld.leistungsdatum')} imLink /></span><input type="date" bind:value={leistungsdatum} /></label>
        {/if}
        {#if erhalten || fragtErhalten(error)}<label class="field"><span use:tip={t('beleg.feld.rechnung_erhalten_am.tip')}>{t('beleg.feld.rechnung_erhalten_am')}</span><input type="date" bind:value={erhalten} required /></label>{/if}
        <WieBezahlt bind:value={bezahlt} />
      </div>
      <Refusal {error} />
      <p class="actions left">
        {#if !offen.length && !fehlt.length}<button type="button" class="btn primary" disabled={busy} onclick={buchen}>{t('karte.passt')}</button>{/if}
        <a class="btn" href={href(`${hier}/${e.case_id}`)}>{t('karte.ansehen')}</a>
      </p>
      {#if offen.length || fehlt.length}<p class="quiet">{t('karte.erst_pruefen')}</p>{/if}
    {/if}
  {/if}
</article>
