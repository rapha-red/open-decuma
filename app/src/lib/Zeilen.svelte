<script lang="ts" module>
  import { cent, dezimal } from './buch'
  /** One line of a Beleg per tax rate, as typed (amounts in the field format of the language). */
  export type Zeile = { kategorie: string; netto: string; satz: string; steuer: string; brutto: string; leistungsdatum?: string; kostenstelle?: string; auto?: Partial<Record<Betrag, boolean>> }
  type Betrag = 'netto' | 'steuer' | 'brutto'
  export const leereZeile = (): Zeile => ({ kategorie: '', netto: '', satz: '', steuer: '', brutto: '' })
  /** A line for the API: what was typed or read; an amount the form only derived is left out, so
   *  the instance computes the tax per invoice and rate. */
  export function zeileEingabe(z: Zeile) {
    const betrag = (k: Betrag) => (z.auto?.[k] || cent(z[k]) === null ? undefined : dezimal(cent(z[k])!))
    return { kategorie: z.kategorie || undefined, netto: betrag('netto'), steuersatz: z.satz || undefined, steuer: betrag('steuer'), brutto: betrag('brutto'), leistungsdatum: z.leistungsdatum || undefined, kostenstelle_id: z.kostenstelle || undefined }
  }
</script>

<script lang="ts">
  // Kategorie and amounts per tax rate. Net, rate, tax and gross keep each other consistent while
  // typing; the sums stand below. Konto and Steuerschlüssel only in the Profi-Ansicht.
  import { t } from './i18n.svelte'
  import { app } from './app.svelte'
  import { eingabe, geld, steuerVon, nettoVon, type Kategorie } from './buch'
  import Icon from './Icon.svelte'
  import { query } from './api'

  let { zeilen = $bindable(), liste, id }: { zeilen: Zeile[]; liste: Kategorie[]; id: string } = $props()

  const saetze = (k: string) => Object.keys(liste.find((x) => x.schluessel === k)?.steuerschluessel ?? {})
  function kategorie(z: Zeile) {
    const s = saetze(z.kategorie)
    // A Kategorie that asks (Fachbücher, Porto, Fortbildung) preselects its proposal; the person confirms the rate.
    const v = liste.find((x) => x.schluessel === z.kategorie)?.vorschlag
    if (v && s.includes(v)) z.satz = v
    else if (!s.includes(z.satz)) z.satz = s[0] ?? ''
    vonNetto(z)
  }
  function vonNetto(z: Zeile) {
    const n = cent(z.netto)
    if (n === null) return
    const st = steuerVon(n, z.satz)
    z.steuer = eingabe(st)
    z.brutto = eingabe(n + st)
    z.auto = { steuer: true, brutto: true }
  }
  function vonBrutto(z: Zeile) {
    const b = cent(z.brutto)
    if (b === null) return
    const n = nettoVon(b, z.satz)
    z.netto = eingabe(n)
    z.steuer = eingabe(b - n)
    z.auto = { netto: true, steuer: true }
  }
  function vonSteuer(z: Zeile) {
    const n = cent(z.netto)
    const st = cent(z.steuer)
    if (n !== null && st !== null) z.brutto = eingabe(n + st)
    z.auto = { brutto: true }
  }
  const summe = (k: 'netto' | 'steuer' | 'brutto') => zeilen.reduce((a, z) => a + (cent(z[k]) ?? 0), 0)
  const kat = (k: string) => liste.find((x) => x.schluessel === k)
  // The Kostenstelle of a line is offered once one exists (active ones only).
  let kostenstellen = $state<{ kostenstelle_id: string; nummer: string; bezeichnung: string }[]>([])
  query('kostenstelle.liste', { filter: { zustand: ['aktiv'] }, pro_seite: 100 }).then((r) => (kostenstellen = r.zeilen as typeof kostenstellen), () => {})
</script>

{#each zeilen as z, i (i)}
  <fieldset class="zeile">
    <legend>{zeilen.length > 1 ? t('erfassen.zeile_n', { n: i + 1 }) : t('erfassen.zeile')}</legend>
    <label class="field">
      <span>{t('beleg.feld.kategorie')}</span>
      <select id={`${id}-kat-${i}`} bind:value={z.kategorie} onchange={(e) => ((z.kategorie = e.currentTarget.value), kategorie(z))} required>
        <option value="" disabled>{t('erfassen.kategorie.waehlen')}</option>
        {#each liste as k (k.schluessel)}<option value={k.schluessel}>{k.satz}</option>{/each}
      </select>
    </label>
    {#if kat(z.kategorie)?.nachfrage}<p class="quiet small" data-testid="nachfrage">{kat(z.kategorie)!.nachfrage}</p>{/if}
    {#if app.profi && kat(z.kategorie)}<p class="quiet mono">{kat(z.kategorie)!.konto} · {kat(z.kategorie)!.steuerschluessel[z.satz] ?? ''}</p>{/if}
    <div class="satz">
      <label class="field"><span>{t('beleg.feld.netto')}</span><input inputmode="decimal" bind:value={z.netto} oninput={() => vonNetto(z)} /></label>
      <label class="field">
        <span>{t('beleg.feld.steuersatz')}</span>
        <select bind:value={z.satz} onchange={(e) => ((z.satz = e.currentTarget.value), vonNetto(z))} disabled={saetze(z.kategorie).length < 2}>
          {#each saetze(z.kategorie) as s (s)}<option value={s}>{s.replace(/\.0+$/, '')} %</option>{/each}
          {#if !saetze(z.kategorie).length}<option value="">–</option>{/if}
        </select>
      </label>
      <label class="field"><span>{t('beleg.feld.steuer')}</span><input inputmode="decimal" bind:value={z.steuer} oninput={() => vonSteuer(z)} /></label>
      <label class="field"><span>{t('beleg.feld.brutto')}</span><input inputmode="decimal" bind:value={z.brutto} oninput={() => vonBrutto(z)} /></label>
    </div>
    {#if kostenstellen.length}
      <label class="field">
        <span>{t('kst')}</span>
        <select bind:value={z.kostenstelle}>
          <option value="">{t('kst.ohne')}</option>
          {#each kostenstellen as k (k.kostenstelle_id)}<option value={k.kostenstelle_id}>{k.nummer} {k.bezeichnung}</option>{/each}
        </select>
      </label>
    {/if}
    {#if zeilen.length > 1}
      <label class="field"><span>{t('erfassen.zeile.leistungsdatum')}</span><input type="date" bind:value={z.leistungsdatum} /></label>
      <button type="button" class="link-btn" onclick={() => zeilen.splice(i, 1)}><Icon name="close" size={14} />{t('erfassen.zeile.entfernen', { n: i + 1 })}</button>
    {/if}
  </fieldset>
{/each}
<p><button type="button" class="link-btn" onclick={() => {
        zeilen.push({ ...leereZeile(), kategorie: zeilen.at(-1)?.kategorie ?? '' })
        kategorie(zeilen[zeilen.length - 1])
      }}>{t('erfassen.zeile.hinzu')}</button></p>
<dl class="summen">
  <div><dt>{t('beleg.feld.netto')}</dt><dd>{geld(summe('netto'))}</dd></div>
  <div><dt>{t('beleg.feld.steuer')}</dt><dd>{geld(summe('steuer'))}</dd></div>
  <div><dt>{t('beleg.feld.brutto')}</dt><dd><strong>{geld(summe('brutto'))}</strong></dd></div>
</dl>
