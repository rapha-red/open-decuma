<script lang="ts" module>
  import { cent, dezimal, eingabe, steuerVon, nettoVon, type Belegdaten, type Kategorie } from './buch'
  /** One line of a Beleg per tax rate, as typed (amounts in the field format of the language). */
  export type Zeile = { kategorie: string; netto: string; satz: string; steuer: string; brutto: string; leistungsdatum?: string; schluessel?: string; kostenstelle?: string; istLeistung?: boolean; geliefertAm?: string; auto?: Partial<Record<Betrag, boolean>> }
  type Betrag = 'netto' | 'steuer' | 'brutto'
  /** A line whose Kategorie asks what tax the Beleg shows and which has no answer yet: no booking. */
  export const frageOffen = (zeilen: Zeile[], liste: { schluessel: string; nachfrage?: string | null }[]) =>
    zeilen.some((z) => !z.satz && !z.schluessel && !!liste.find((k) => k.schluessel === z.kategorie)?.nachfrage)
  /** A line that can carry Vorsteuer from the invoice (a rate above zero whose key of the Kategorie
   *  is not VST_KEINE): only then the day the invoice was received decides a period. */
  export const mitVorsteuer = (zeilen: Zeile[], liste: { schluessel: string; steuerschluessel: Record<string, string> }[]) =>
    zeilen.some((z) => {
      const satz = Number(z.satz.replace(',', '.'))
      if (!(satz > 0)) return false
      const key = liste.find((k) => k.schluessel === z.kategorie)?.steuerschluessel[z.satz.replace(/\.0+$/, '')]
      return key !== 'VST_KEINE'
    })
  export const leereZeile = (): Zeile => ({ kategorie: '', netto: '', satz: '', steuer: '', brutto: '' })
  const text = (x: { wert: unknown } | null | undefined) => (x?.wert == null ? '' : String(x.wert))
  /** The lines of stored Belegdaten as typed lines; a Beleg read with only its gross amount gives one line. */
  export function zeilenAus(fd: Belegdaten['felder'] | null | undefined): Zeile[] {
    const z = (fd?.zeilen ?? []).map((z) => ({ kategorie: text(z.kategorie), netto: eingabe(cent(text(z.netto))), satz: text(z.steuersatz), steuer: eingabe(cent(text(z.steuer))), brutto: eingabe(cent(text(z.brutto))), kostenstelle: (z as { kostenstelle_id?: string | null }).kostenstelle_id ?? undefined }))
    return !z.length && fd?.brutto ? [{ kategorie: '', netto: '', satz: '', steuer: '', brutto: eingabe(cent(text(fd.brutto))) }] : z
  }
  /** The read invoice details the forms do not show, carried into the capture as read (so that
   *  booking keeps them and their origin). */
  export function weitereAngaben(fd: Belegdaten['felder'] | null | undefined) {
    const f = (fd ?? {}) as Record<string, { wert: unknown } | null | undefined>
    // read field (stored Belegdaten keep their keys) -> payload field
    const keys = { belegart: 'belegart', aussteller_anschrift: 'issuer_postal_address', aussteller_steuernummer: 'issuer_steuernummer', issuer_ust_idnr: 'issuer_ust_idnr', empfaenger: 'empfaenger', empfaenger_anschrift: 'recipient_postal_address', leistung: 'leistung', skonto: 'skonto', prepaid_credit: 'prepaid_credit', issuer_answer: 'issuer_answer' } as const
    return Object.fromEntries(Object.entries(keys).filter(([k]) => f[k]?.wert != null).map(([k, p]) => [p, f[k]!.wert])) as Record<(typeof keys)[keyof typeof keys], never>
  }
  type Vorschlagszeile = { category?: string | null; netto?: unknown; steuersatz?: unknown; steuer?: unknown; brutto?: unknown; steuerschluessel?: string | null }
  /** The lines as the Vorschlag proposes them where the reading named no Kategorie or the same one:
   *  its Kategorie, its key and its rate. A rate the Vorschlag leaves open (a fee that may be a
   *  tax-free payment service) stays open: the rate 0 of the Beleg is no answer. */
  export function mitVorschlag(z: Zeile[], vorschlag: Vorschlagszeile[] | null | undefined): Zeile[] {
    const s = (x: unknown) => (x == null ? '' : String(x))
    const betrag = (x: unknown) => eingabe(cent(s(x)))
    return z.map((x, i) => {
      const v = vorschlag?.[i]
      if (!v?.category || (x.kategorie && x.kategorie !== v.category)) return x
      const brutto = v.brutto == null ? x.brutto : betrag(v.brutto)
      // With a key and only the gross amount, that is the base too: shown, not sent.
      const basis = v.netto == null && !!v.steuerschluessel
      const netto = basis ? brutto : v.netto == null ? x.netto : betrag(v.netto)
      return { ...x, kategorie: v.category, satz: s(v.steuersatz), schluessel: v.steuerschluessel ?? undefined, steuer: betrag(v.steuer), brutto, netto, auto: basis ? { netto: true } : x.auto }
    })
  }
  /** The effective rate and amounts (cents) of a line, derived the same way whether it gives the net
   *  or the gross amount: another way of giving the same amount is no change (#50). A § 13b line (key
   *  RC_…) pays its net amount; its tax is owed on top. */
  export function wirksam(z: Zeile, liste: Kategorie[]) {
    const satz = z.satz.replace(/\.0+$/, '')
    const rc = !!liste.find((k) => k.schluessel === z.kategorie)?.steuerschluessel[satz]?.startsWith('RC_')
    const p = rc ? '' : satz
    let [netto, steuer, brutto] = [cent(z.netto), cent(z.steuer), cent(z.brutto)]
    if (netto === null && brutto !== null) netto = steuer !== null && !rc ? brutto - steuer : nettoVon(brutto, p)
    if (netto !== null && brutto === null) brutto = netto + (rc ? 0 : (steuer ?? steuerVon(netto, p)))
    if (netto !== null && steuer === null) steuer = rc ? steuerVon(netto, satz) : brutto! - netto
    return { satz, netto, steuer, brutto }
  }
  /** A line for the API: what was typed or read; an amount the form only derived is left out, so
   *  the instance computes the tax per invoice and rate. */
  export function zeileEingabe(z: Zeile) {
    const betrag = (k: Betrag) => (z.auto?.[k] || cent(z[k]) === null ? undefined : dezimal(cent(z[k])!))
    return { category: z.kategorie || undefined, netto: betrag('netto'), steuersatz: z.satz || undefined, steuerschluessel: z.schluessel, steuer: betrag('steuer'), brutto: betrag('brutto'), leistungsdatum: z.leistungsdatum || undefined, is_service: z.istLeistung, delivered_on: z.geliefertAm || undefined, cost_center_id: z.kostenstelle || undefined }
  }
</script>

<script lang="ts">
  import Glosse from './Glosse.svelte'
  // Kategorie and amounts per tax rate. Net, rate, tax and gross keep each other consistent while
  // typing; the sums stand below. Konto and Steuerschlüssel only in the Profi-Ansicht.
  import { t } from './i18n.svelte'
  import { app } from './app.svelte'
  import { geld } from './buch'
  import Icon from './Icon.svelte'
  import { query } from './api'

  let { zeilen = $bindable(), liste, id, waehrung }: { zeilen: Zeile[]; liste: Kategorie[]; id: string; waehrung?: string } = $props()
  /** A Beleg in a foreign currency shows its amounts in that currency, not in euros. */
  const fremd = $derived(!!waehrung && waehrung !== 'EUR')
  const betrag = (c: number | null) => (fremd ? geld(c).replace('€', waehrung!) : geld(c))

  const saetze = (k: string) => Object.keys(liste.find((x) => x.schluessel === k)?.steuerschluessel ?? {})
  function kategorie(z: Zeile) {
    const s = saetze(z.kategorie)
    z.schluessel = undefined
    // A Kategorie that asks (Fachbücher, Porto, Fortbildung): no rate until the person answers what
    // the Beleg shows (R5, R7); only the gross amount stands until then.
    if (kat(z.kategorie)?.nachfrage) z.satz = ''
    else if (!s.includes(z.satz)) z.satz = s[0] ?? ''
    if (z.satz) vonNetto(z)
  }
  /** The answer to the question of a Kategorie: the rate the Beleg shows; net and tax from the gross. */
  function antworten(z: Zeile, satz: string) {
    z.satz = satz
    z.schluessel = undefined
    if (cent(z.brutto) === null) vonNetto(z)
    else vonBrutto(z)
  }
  const offen = (z: Zeile) => !!kat(z.kategorie)?.nachfrage && !z.satz && !z.schluessel
  /** The rate of a line; with a key of the Vorschlag the one that has it. */
  const satzVon = (z: Zeile) => z.satz || (z.schluessel && Object.entries(kat(z.kategorie)?.steuerschluessel ?? {}).find(([, k]) => k === z.schluessel)?.[0]) || ''
  const satzText = (s: string) => (Number(s) === 0 ? t('kq.keine') : `${s.replace(/\.0+$/, '')} %`)
  /** § 13b (a key RC_…): the invoice shows no German tax; what is paid is the net amount, the tax
   *  is owed by the Mandant on top (R6). */
  const rc = (z: Zeile) => !!(z.schluessel ?? kat(z.kategorie)?.steuerschluessel[z.satz])?.startsWith('RC_')
  function vonNetto(z: Zeile) {
    const n = cent(z.netto)
    if (n === null) return
    const st = steuerVon(n, satzVon(z))
    z.steuer = eingabe(st)
    z.brutto = eingabe(rc(z) ? n : n + st)
    z.auto = { steuer: true, brutto: true }
  }
  function vonBrutto(z: Zeile) {
    const b = cent(z.brutto)
    if (b === null) return
    if (rc(z)) {
      z.netto = eingabe(b)
      z.steuer = eingabe(steuerVon(b, satzVon(z)))
      // The amount of a § 13b invoice is its net amount: sent as netto.
      z.auto = { brutto: true, steuer: true }
      return
    }
    const n = nettoVon(b, satzVon(z))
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
  let kostenstellen = $state<{ cost_center_id: string; number: string; name: string }[]>([])
  query('cost_center.list', { filter: { state: ['aktiv'] }, per_page: 100 }).then((r) => (kostenstellen = r.rows as typeof kostenstellen), () => {})
</script>

{#each zeilen as z, i (i)}
  <fieldset class="zeile">
    <legend>{zeilen.length > 1 ? t('erfassen.zeile_n', { n: i + 1 }) : t('erfassen.zeile')}</legend>
    <label class="field">
      <span><Glosse text={t('beleg.feld.kategorie')} /></span>
      <select id={`${id}-kat-${i}`} bind:value={z.kategorie} onchange={(e) => ((z.kategorie = e.currentTarget.value), kategorie(z))} required>
        <option value="" disabled>{t('erfassen.kategorie.waehlen')}</option>
        {#each liste as k (k.schluessel)}<option value={k.schluessel}>{k.satz}</option>{/each}
      </select>
    </label>
    {#if kat(z.kategorie)?.nachfrage}
      <div class="naechster" class:attn={offen(z)} role="group" aria-label={t('naechster.label')} data-testid="nachfrage">
        <p>{kat(z.kategorie)!.nachfrage}</p>
        <div class="actions left">
          {#each saetze(z.kategorie) as s (s)}<button type="button" class="btn" class:primary={offen(z) && s === kat(z.kategorie)!.vorschlag} aria-pressed={z.satz === s} onclick={() => antworten(z, s)}>{satzText(s)}</button>{/each}
        </div>
        <p class="small">{t(offen(z) ? 'kq.line' : 'kq.beantwortet')}</p>
      </div>
    {/if}
    {#if app.profi && kat(z.kategorie)}<p class="quiet mono">{kat(z.kategorie)!.konto} · {z.schluessel ?? kat(z.kategorie)!.steuerschluessel[z.satz] ?? ''}</p>{/if}
    {#if offen(z)}
      <label class="field"><span>{t('beleg.feld.brutto')}</span><input inputmode="decimal" bind:value={z.brutto} oninput={() => (z.auto = {})} /></label>
    {:else}
    <div class="satz">
      <label class="field"><span>{t('beleg.feld.netto')}</span><input inputmode="decimal" bind:value={z.netto} oninput={() => vonNetto(z)} /></label>
      <label class="field">
        <span>{t('beleg.feld.steuersatz')}</span>
        <select value={satzVon(z)} onchange={(e) => ((z.satz = e.currentTarget.value), (z.schluessel = undefined), vonNetto(z))} disabled={saetze(z.kategorie).length < 2}>
          {#each saetze(z.kategorie) as s (s)}<option value={s}>{s.replace(/\.0+$/, '')} %</option>{/each}
          {#if !saetze(z.kategorie).length}<option value="">–</option>{/if}
        </select>
      </label>
      <label class="field"><span>{t('beleg.feld.steuer')}</span><input inputmode="decimal" bind:value={z.steuer} oninput={() => vonSteuer(z)} /></label>
      <label class="field"><span>{t('beleg.feld.brutto')}</span><input inputmode="decimal" bind:value={z.brutto} oninput={() => vonBrutto(z)} /></label>
    </div>
    {/if}
    {#if kostenstellen.length}
      <label class="field">
        <span>{t('kst')}</span>
        <select bind:value={z.kostenstelle}>
          <option value="">{t('kst.ohne')}</option>
          {#each kostenstellen as k (k.cost_center_id)}<option value={k.cost_center_id}>{k.number} {k.name}</option>{/each}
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
  {#if !zeilen.some(offen)}
    <div><dt>{t('beleg.feld.netto')}</dt><dd>{betrag(summe('netto'))}</dd></div>
    <div><dt>{t('beleg.feld.steuer')}</dt><dd>{betrag(summe('steuer'))}</dd></div>
  {/if}
  <div><dt>{t('beleg.feld.brutto')}</dt><dd><strong>{betrag(summe('brutto'))}</strong></dd></div>
</dl>
{#if fremd}<p class="small" data-testid="fremdwaehrung">{t('erfassen.fremdwaehrung', { w: waehrung! })}</p>{/if}
{#if zeilen.some(rc)}<p class="small" data-testid="rc">{t('rc.line', { tax: geld(zeilen.filter(rc).reduce((a, z) => a + (cent(z.steuer) ?? steuerVon(cent(z.netto) ?? 0, satzVon(z))), 0)) })}</p>{/if}
