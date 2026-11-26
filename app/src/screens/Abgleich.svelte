<script lang="ts">
  import Glosse from '../lib/Glosse.svelte'
  // Abgleich of one Bankumsatz (`#/ausgaben/zahlungen/<umsatz_id>`): what it is linked to, with
  // "Zuordnung lösen", or the candidates the rules found as rows with their reasons; a person chooses
  // one or several and "Zuordnen" stays at the foot of the sheet (one hand on the phone). Other
  // Offene Posten and a Beleg without Buchung can be chosen by hand. A difference to the remainder
  // offers "Rest bleibt offen" and "Bankgebühr". Without a candidate the Rückfrage asks what it is.
  import { command, query, type Schemas, type Warnung } from '../lib/api'
  import { zaehlen } from '../lib/app.svelte'
  import { t, datum } from '../lib/i18n.svelte'
  import { href } from '../lib/router.svelte'
  import { toast } from '../lib/toast.svelte'
  import { cent, geld, dezimal, kategorien, type Kategorie } from '../lib/buch'
  import { liste } from '../lib/liste'
  import type { Abgleich, Kandidat, Posten } from '../lib/bank'
  import type { Key } from '../lib/strings'
  import Sheet from '../lib/Sheet.svelte'
  import Refusal from '../lib/Refusal.svelte'
  import Warnungen from '../lib/Warnungen.svelte'
  import Confirm from '../lib/Confirm.svelte'
  import Choice from './Choice.svelte'

  let { umsatzId, close, trail }: { umsatzId: string; close: string; trail: [string, string][] } = $props()

  let a = $state<Abgleich | null>(null)
  let error = $state<unknown>(null)
  let warnungen = $state<Warnung[]>([])
  let busy = $state(false)
  /** Chosen rows: `posten:<id>` (several), or one `zahlung:<id>`, `umbuchung:<id>`. */
  let wahl = $state<string[]>([])
  let differenz = $state('rest_offen')
  let erlassGrund = $state('')
  let andere = $state<Posten[]>([])
  let belege = $state<Schemas['Belegzeile'][]>([])

  async function laden() {
    try {
      a = await query('bank_transaction.get', { umsatz_id: umsatzId })
      // The Eigenbeleg starts from the bank line: the payee of an outgoing payment and the purpose.
      if (!eb.empfaenger && Number(a.umsatz.betrag) < 0) eb.empfaenger = a.umsatz.name ?? ''
      if (!eb.zweck) eb.zweck = a.umsatz.verwendungszweck ?? ''
      // The one candidate that fits is preselected; the person still confirms it.
      wahl = a.passt ? a.kandidaten.filter((k) => k.passt).map(schluessel) : []
      // A proposed answer of the decision port is preselected; the person still confirms it.
      const vs = a.rueckfrage?.zustand === 'offen' ? a.rueckfrage.vorschlag : null
      if (vs?.antwort === 'kein_beleg' && !antwort) {
        antwort = 'kein_beleg'
        kats = (await kategorien(a.umsatz.buchungstag)).filter((x) => x.richtung === 'ausgabe')
        eb.kategorie = vs.kategorie
        eb.satz = saetze.length === 1 ? saetze[0] : ''
      }
      if (Number(a.offen) !== 0 && !a.rueckfrage) {
        const art = Number(a.umsatz.betrag) > 0 ? 'forderung' : 'verbindlichkeit'
        liste<Posten>('open_item.list', { filter: { art, state: 'offen' }, sort: 'date', seite: 1, pro: 500 }).then((p) => (andere = p.rows.filter((x) => !a!.kandidaten.some((k) => k.posten_id === x.posten_id))), () => {})
        liste<Schemas['Belegzeile']>('beleg.list', { filter: { status: 'ohne_buchung' }, sort: '-eingang_am', seite: 1, pro: 100 }).then((p) => (belege = p.rows), () => {})
      }
    } catch (e) {
      error = e
    }
  }
  laden()

  const schluessel = (k: Kandidat) =>
    k.art === 'fixkosten' ? `fixkosten:${k.lauf_id}` : `${k.art === 'zahlung' ? 'zahlung' : k.art === 'umbuchung' ? 'umbuchung' : 'posten'}:${k.art === 'zahlung' ? k.buchung_id : k.art === 'umbuchung' ? k.umsatz_id : k.posten_id}`
  function waehlen(key: string, an: boolean) {
    // A payment or a transfer is the one link; Posten may be several.
    if (!an) wahl = wahl.filter((x) => x !== key)
    else if (key.startsWith('posten:')) wahl = [...wahl.filter((x) => x.startsWith('posten:')), key]
    else wahl = [key]
  }

  const betrag = $derived(a ? (cent(String(a.umsatz.betrag)) ?? 0) : 0)
  const offen = $derived(a ? Math.abs(cent(String(a.offen)) ?? 0) : 0)
  const zugeordnet = $derived(a?.zuordnungen.filter((z) => !z.geloest_am) ?? [])
  const reste = $derived(new Map([...(a?.kandidaten ?? []).filter((k) => k.posten_id).map((k) => [k.posten_id!, Math.abs(cent(String(k.betrag)) ?? 0)] as const), ...andere.map((p) => [p.posten_id, Math.abs(cent(String(p.rest)) ?? 0)] as const)]))
  const posten = $derived(wahl.filter((x) => x.startsWith('posten:')).map((x) => x.slice(7)))
  /** Positive: less than the remainders (the rest stays open or is a fee); negative: more. */
  const diff = $derived(posten.length ? posten.reduce((s, p) => s + (reste.get(p) ?? 0), 0) - offen : 0)

  async function zuordnen() {
    busy = true
    error = null
    warnungen = []
    try {
      const [art, id] = wahl[0].split(':')
      const p: Parameters<typeof command<'bank_transaction.assign'>>[1] =
        art === 'fixkosten' ? { umsatz_id: umsatzId, fixkosten_lauf_id: id } : art === 'zahlung' ? { umsatz_id: umsatzId, zahlung_buchung_id: id } : art === 'umbuchung' ? { umsatz_id: umsatzId, umbuchung_umsatz_id: id } : { umsatz_id: umsatzId, posten, differenz: diff > 0 ? (differenz === 'bankgebuehr' ? 'bankgebuehr' : 'rest_offen') : undefined }
      const r = await command('bank_transaction.assign', p, { idempotencyKey: crypto.randomUUID() })
      // Rest erlassen: the payment leaves the rest open, then the rest is waived for good. A
      // refused waiver leaves the payment linked and the rest open; its refusal is shown.
      let erlass: unknown = null
      if (diff > 0 && differenz === 'rest_erlassen') {
        await command('open_item.write_off_remainder', { posten_id: posten[0], datum: a!.umsatz.buchungstag, lieferant_verzichtet: betrag < 0 }, { begruendung: erlassGrund.trim(), idempotencyKey: crypto.randomUUID() }).catch((e) => (erlass = e))
      }
      toast(t('abgleich.zugeordnet'))
      zaehlen()
      await laden()
      warnungen = r.warnungen ?? []
      error = erlass
    } catch (e) {
      error = e
    } finally {
      busy = false
    }
  }

  let loesenFrage = $state(false)
  let begruendung = $state('')
  async function loesen() {
    const r = await command('bank_transaction.unassign', { umsatz_id: umsatzId }, { begruendung: begruendung.trim(), idempotencyKey: crypto.randomUUID() })
    toast(t('abgleich.geloest'))
    zaehlen()
    begruendung = ''
    await laden()
    warnungen = r.warnungen ?? []
  }

  // The Rückfrage of a Bankumsatz without candidate: typed answers through bank_transaction.clarify.
  let antwort = $state<'kein_beleg' | 'privat' | 'anzahlung' | null>(null)
  // "Beleg folgt" for an own Anzahlung paid before the supplier's invoice: booked on the Anzahlung Konto of what is ordered.
  const ARTEN = ['service', 'goods', 'intangible_asset', 'equipment', 'machinery', 'building', 'land'] as const
  let bestellt = $state<(typeof ARTEN)[number]>('service')
  let kats = $state<Kategorie[]>([])
  const eb = $state({ kategorie: '', satz: '', empfaenger: '', zweck: '', begruendung: '' })
  const kat = $derived(kats.find((k) => k.schluessel === eb.kategorie))
  const saetze = $derived(kat ? Object.keys(kat.steuerschluessel) : [])
  function frage(code: string) {
    if (code === 'beleg_folgt') return klaeren('beleg_folgt')
    antwort = code as 'kein_beleg' | 'privat' | 'anzahlung'
    if (code === 'kein_beleg' && !kats.length) kategorien(a!.umsatz.buchungstag).then((k) => (kats = k.filter((x) => x.richtung === (betrag > 0 ? 'einnahme' : 'ausgabe'))), (e) => (error = e))
  }
  async function klaeren(code: string, e?: SubmitEvent) {
    e?.preventDefault()
    busy = true
    error = null
    try {
      const folgt = code === 'beleg_folgt' || code === 'anzahlung'
      const r = await command('bank_transaction.clarify', {
        umsatz_id: umsatzId,
        antwort: (code === 'anzahlung' ? 'beleg_folgt' : code) as 'beleg_folgt',
        kategorie: code === 'kein_beleg' ? eb.kategorie : undefined,
        steuersatz: code === 'kein_beleg' && eb.satz ? eb.satz : undefined,
        eigenbeleg: folgt ? undefined : { begruendung: eb.begruendung.trim(), empfaenger: eb.empfaenger.trim(), zweck: eb.zweck.trim() },
        prepayment_for: code === 'anzahlung' ? bestellt : undefined,
      })
      toast(t(r.buchung_id ? 'toast.gebucht' : 'toast.beantwortet'))
      antwort = null
      zaehlen()
      await laden()
    } catch (err) {
      error = err
    } finally {
      busy = false
    }
  }

  const ART: Record<string, Key> = { posten: 'abgleich.art.posten', zahlung: 'abgleich.art.zahlung', umbuchung: 'abgleich.art.umbuchung', rueckbuchung: 'abgleich.art.rueckbuchung', fixkosten: 'abgleich.art.fixkosten' }
  const von = () => location.hash.slice(1)
</script>

<Sheet title={a?.umsatz.name || a?.umsatz.verwendungszweck || t('abgleich.titel')} sub={a ? `${t(`umsatz.${a.zustand}` as Key)} · ${t('abgleich.bankumsatz')} · ${datum(a.umsatz.buchungstag)}` : undefined} {close} {trail}>
  {#if a}
    <p class="hero betrag" data-testid="umsatz-betrag">{geld(a.umsatz.betrag)}</p>

    {#if zugeordnet.length}
      <section aria-labelledby="ab-zu">
        <h3 id="ab-zu">{t('abgleich.zugeordnet_zu')}</h3>
        <ul class="rows">
          {#each zugeordnet as z (z.zuordnung_id)}
            <li class="row static zuo">
              <span><a href={href(`/auswertungen/journal/${z.buchung_id}`)}>{t('abgleich.buchung', { nr: z.nummer })}</a>{#if !z.eigene_buchung}<br /><span class="quiet small">{t('abgleich.von_hand')}</span>{/if}</span>
              <span>{#each z.posten as p (p)}<a href={href(`/auswertungen/offene-posten/${p}`, { von: von() })}>{t('abgleich.posten_ansehen')}</a> {/each}</span>
              <span class="betrag">{geld(z.betrag)}</span>
            </li>
          {/each}
        </ul>
      </section>
    {/if}

    {#if a.rueckfrage && a.rueckfrage.zustand === 'offen'}
      <div class="naechster attn" role="group" aria-label={t('naechster.label')}>
        <p><span class="label">{t('naechster.label')}</span> {a.rueckfrage.frage}</p>
        {#if a.rueckfrage.vorschlag}{@const vs = a.rueckfrage.vorschlag}
          <p class="quiet small" data-testid="vorschlag-grund">{t('rueckfrage.vorschlag', { was: (vs.antwort === 'beleg_folgt' ? null : vs.kategorie_text) ?? a.rueckfrage.antworten.find((x) => x.code === vs.antwort)?.text ?? vs.antwort, grund: vs.grund })}</p>
        {/if}
        <div class="actions left">
          {#each a.rueckfrage.antworten as x (x.code)}<button type="button" class={a.rueckfrage.vorschlag?.antwort === x.code ? 'btn primary' : 'btn'} aria-pressed={antwort === x.code || a.rueckfrage.vorschlag?.antwort === x.code} disabled={busy} onclick={() => frage(x.code)}>{x.text}</button>{/each}
          {#if betrag < 0 && a.rueckfrage.antworten.some((x) => x.code === 'beleg_folgt')}<button type="button" class="btn" aria-pressed={antwort === 'anzahlung'} disabled={busy} onclick={() => frage('anzahlung')}>{t('abgleich.anzahlung')}</button>{/if}
        </div>
      </div>
      {#if antwort}
        <form id="klaeren" onsubmit={(e) => klaeren(antwort!, e)}>
          {#if antwort === 'kein_beleg'}
            <div class="field">
              <label for="kl-kat"><Glosse text={t('beleg.feld.kategorie')} imLink /></label>
              <select id="kl-kat" bind:value={eb.kategorie} onchange={() => (eb.satz = saetze.length === 1 ? saetze[0] : '')} required>
                <option value="" disabled>{t('erfassen.kategorie.waehlen')}</option>
                {#each kats as k (k.schluessel)}<option value={k.schluessel}>{k.satz}</option>{/each}
              </select>
            </div>
            {#if saetze.length > 1}
              <div class="field">
                <label for="kl-satz">{t('beleg.feld.steuersatz')}</label>
                <select id="kl-satz" bind:value={eb.satz} required>{#each saetze as s (s)}<option value={s}>{s} %</option>{/each}</select>
              </div>
            {/if}
          {/if}
          {#if antwort === 'anzahlung'}
            <p class="quiet">{t('erfassen.anzahlung.l')}</p>
            <div class="field">
              <label for="kl-bestellt">{t('erfassen.anzahlung.was')}</label>
              <select id="kl-bestellt" bind:value={bestellt}>{#each ARTEN as x (x)}<option value={x}>{t(`erfassen.anzahlung.${x}` as Key)}</option>{/each}</select>
            </div>
          {:else}
          <fieldset>
            <legend><Glosse text={t('eigenbeleg.titel')} imLink /></legend>
            <p class="quiet">{t('eigenbeleg.zeile')}</p>
            <label class="field"><span>{t('eigenbeleg.empfaenger')}</span><input bind:value={eb.empfaenger} required /></label>
            <label class="field"><span>{t('eigenbeleg.zweck')}</span><input bind:value={eb.zweck} required /></label>
            <label class="field"><span>{t('eigenbeleg.begruendung')}</span><textarea bind:value={eb.begruendung} required rows="2"></textarea></label>
          </fieldset>
          {/if}
        </form>
      {/if}
      {#if a.vorgang_id}<p><a href={href(`/eingang/${a.vorgang_id}`)}>{t('abgleich.zum_vorgang')}</a></p>{/if}
    {:else if a.rueckfrage?.antwort === 'beleg_folgt'}
      <p class="note">{t('abgleich.beleg_folgt')} <a href="#/startseite/scannen">{t('eingang.hochladen')}</a></p>
    {/if}

    {#if Number(a.offen) !== 0 && !(a.rueckfrage && a.rueckfrage.zustand === 'offen')}
      <section aria-labelledby="ab-kand">
        <h3 id="ab-kand">{t(a.kandidaten.length ? 'abgleich.kandidaten' : 'abgleich.keine_kandidaten')}</h3>
        <ul class="rows kandidaten">
          {#each a.kandidaten as k (schluessel(k))}
            {@const key = schluessel(k)}
            <li>
              <label class="kandidat">
                <input type="checkbox" checked={wahl.includes(key)} onchange={(e) => waehlen(key, e.currentTarget.checked)} />
                <span>
                  <span class="strong">{k.text}</span>{#if k.passt}<span class="pill">{t('umsatz.passt')}</span>{/if}<br />
                  <span class="quiet small">{t(ART[k.art] ?? 'abgleich.art.posten')} · {datum(k.datum)} · {k.gruende.map((g) => g.text).join(' · ')}</span>
                </span>
                <span class="betrag">{geld(k.betrag)}</span>
              </label>
            </li>
          {/each}
        </ul>
        {#if andere.length}
          <details open={!a.kandidaten.length}>
            <summary>{t('abgleich.andere', { n: andere.length })}</summary>
            <ul class="rows kandidaten">
              {#each andere as p (p.posten_id)}
                {@const key = `posten:${p.posten_id}`}
                <li>
                  <label class="kandidat">
                    <input type="checkbox" checked={wahl.includes(key)} onchange={(e) => waehlen(key, e.currentTarget.checked)} />
                    <span><span class="strong">{p.text}</span><br /><span class="quiet small">{t('abgleich.art.posten')} · {datum(p.datum)}</span></span>
                    <span class="betrag">{geld(p.rest)}</span>
                  </label>
                </li>
              {/each}
            </ul>
          </details>
        {/if}
        {#if belege.length}
          <details>
            <summary>{t('abgleich.beleg', { n: belege.length })}</summary>
            <ul class="rows">
              {#each belege as b (b.beleg_id)}
                <li><a class="row" href={href('/eingang/neu', { beleg: b.beleg_id, vorgang: b.vorgang_id ?? undefined, umsatz: umsatzId, von: von() })}><span>{b.aussteller || t('beleg.nummer', { n: b.nummer })}</span><span class="quiet">{datum(b.eingang_am)}</span><span class="betrag">{b.brutto != null ? geld(String(b.brutto)) : ''}</span></a></li>
              {/each}
            </ul>
          </details>
        {/if}
        {#if diff > 0}
          <Choice
            name="differenz"
            frage={t('abgleich.differenz', { betrag: geld(diff) })}
            bind:value={differenz}
            options={[['rest_offen', t('abgleich.rest_offen'), null], ...(betrag > 0 ? [['bankgebuehr', t('abgleich.bankgebuehr'), null] as [string, string, null]] : []), ...(posten.length === 1 ? [['rest_erlassen', t('abgleich.rest_erlassen'), betrag > 0 ? 'abgleich.rest_erlassen.forderung' : 'abgleich.rest_erlassen.lieferant'] as [string, string, Key]] : [])]}
          />
          {#if differenz === 'rest_erlassen' && posten.length === 1}
            <label class="field"><span>{t('abgleich.rest_erlassen.grund')}</span><textarea bind:value={erlassGrund} required rows="2" data-testid="erlass-grund"></textarea></label>
          {/if}
        {:else if diff < 0}
          <p class="note">{t('abgleich.mehr', { betrag: geld(-diff) })}</p>
        {/if}
      </section>
    {/if}

    <Warnungen {warnungen} />
    <Refusal {error} />

    <dl class="facts kv">
      <div class="fact"><dt>{t('abgleich.zweck')}</dt><dd>{a.umsatz.verwendungszweck}</dd></div>
      {#if a.umsatz.iban}<div class="fact"><dt>{t('abgleich.iban')}</dt><dd class="mono">{a.umsatz.iban}</dd></div>{/if}
      <div class="fact"><dt>{t('abgleich.bankkonto')}</dt><dd>{a.bankkonto.name}</dd></div>
      <div class="fact"><dt>{t('import.saldo')}</dt><dd class="betrag" data-testid="saldo-danach">{geld(a.saldo_danach)}</dd></div>
      {#if Number(a.zugeordnet) !== 0 && Number(a.offen) !== 0}<div class="fact"><dt>{t('abgleich.offen')}</dt><dd class="betrag">{geld(a.offen)}</dd></div>{/if}
    </dl>
    <p class="quiet small">{t('abgleich.wie')}</p>
  {:else}
    <Refusal {error} />
  {/if}

  {#snippet foot()}
    {#if a && antwort}
      <button type="button" class="btn" onclick={() => (antwort = null)}>{t('aktion.abbrechen')}</button>
      <button type="submit" form="klaeren" class="btn primary" disabled={busy}>{t('abgleich.klaeren')}</button>
    {:else if a && Number(a.offen) !== 0 && !(a.rueckfrage && a.rueckfrage.zustand === 'offen')}
      <button type="button" class="btn primary wide" disabled={busy || !wahl.length || (diff > 0 && differenz === 'rest_erlassen' && !erlassGrund.trim())} onclick={zuordnen}>{posten.length > 1 ? t('abgleich.zuordnen_n', { n: posten.length }) : t('abgleich.zuordnen')}</button>
    {:else if zugeordnet.length}
      <button type="button" class="btn" onclick={() => (loesenFrage = true)}>{t('abgleich.loesen')}</button>
    {/if}
  {/snippet}
</Sheet>

<Confirm bind:open={loesenFrage} title={t('abgleich.loesen.frage')} action={t('abgleich.loesen')} onconfirm={loesen}>
  <p>{t('abgleich.loesen.zeile')}</p>
  <label class="field"><span>{t('feld.begruendung')}</span><textarea bind:value={begruendung} required rows="2"></textarea></label>
</Confirm>

<style>
  .hero {
    font-size: var(--fs-xl);
    font-weight: 700;
    margin: 0 0 var(--s4);
    text-align: left;
  }
  section {
    margin-bottom: var(--s4);
  }
  .kandidat {
    display: grid;
    grid-template-columns: auto minmax(0, 1fr) auto;
    gap: var(--s3);
    align-items: center;
    min-height: 56px;
    padding: var(--s2) 0;
    border-bottom: var(--hairline);
    cursor: pointer;
  }
  .kandidat input {
    width: 22px;
    height: 22px;
  }
  .strong {
    font-weight: 600;
  }
  .zuo {
    grid-template-columns: minmax(0, 1fr) auto auto;
  }
  .pill {
    margin-left: var(--s2);
  }
  .kv {
    grid-template-columns: minmax(0, 1fr);
    margin-top: var(--s4);
  }
  summary {
    cursor: pointer;
    padding: var(--s2) 0;
  }
</style>
