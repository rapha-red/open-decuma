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
  import { heute } from '../lib/mandant'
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
  // A payout of a payment provider: the day its payments arrived there, or the day a person states.
  let customerPaidOn = $state('')
  let receiptDay = $state('')
  let erlassGrund = $state('')
  let erlassBetrieblich = $state(false)
  let andere = $state<Posten[]>([])
  let belege = $state<Schemas['Belegzeile'][]>([])

  async function laden() {
    try {
      a = await query('bank_transaction.get', { bank_transaction_id: umsatzId })
      // The Eigenbeleg starts from the bank line: the payee of an outgoing payment and the purpose.
      if (!eb.empfaenger && Number(a.umsatz.amount) < 0) eb.empfaenger = a.umsatz.name ?? ''
      if (!eb.zweck) eb.zweck = a.umsatz.remittance_info ?? ''
      // The one candidate that fits is preselected; the person still confirms it.
      wahl = a.matches ? a.candidates.filter((k) => k.matches).map(schluessel) : []
      // A proposed answer of the decision port is preselected; the person still confirms it.
      const vs = a.question?.state === 'offen' ? a.question.proposal : null
      if (vs?.answer === 'kein_beleg' && !antwort) {
        antwort = 'kein_beleg'
        kats = (await kategorien(a.umsatz.posting_date)).filter((x) => x.richtung === 'ausgabe')
        eb.kategorie = vs.category
        eb.satz = saetze.length === 1 ? saetze[0] : ''
      }
      if (Number(a.offen) !== 0 && a.question?.state !== 'offen') {
        const art = Number(a.umsatz.amount) > 0 ? 'forderung' : 'verbindlichkeit'
        liste<Posten>('open_item.list', { filter: { kind: art, state: 'offen' }, sort: 'date', seite: 1, pro: 500 }).then((p) => (andere = p.rows.filter((x) => !a!.candidates.some((k) => k.open_item_id === x.open_item_id))), () => {})
        liste<Schemas['Belegzeile']>('beleg.list', { filter: { status: 'ohne_buchung' }, sort: '-eingang_am', seite: 1, pro: 100 }).then((p) => (belege = p.rows), () => {})
      }
    } catch (e) {
      error = e
    }
  }
  laden()

  const schluessel = (k: Kandidat) =>
    k.kind === 'fixkosten' ? `fixkosten:${k.lauf_id}` : `${k.kind === 'zahlung' ? 'zahlung' : k.kind === 'umbuchung' ? 'umbuchung' : 'posten'}:${k.kind === 'zahlung' ? k.buchung_id : k.kind === 'umbuchung' ? k.bank_transaction_id : k.open_item_id}`
  function waehlen(key: string, an: boolean) {
    // A payment or a transfer is the one link; Posten may be several.
    if (!an) wahl = wahl.filter((x) => x !== key)
    else if (key.startsWith('posten:')) wahl = [...wahl.filter((x) => x.startsWith('posten:')), key]
    else wahl = [key]
  }

  const betrag = $derived(a ? (cent(String(a.umsatz.amount)) ?? 0) : 0)
  const offen = $derived(a ? Math.abs(cent(String(a.offen)) ?? 0) : 0)
  const zugeordnet = $derived(a?.assignments.filter((z) => !z.resolved_at) ?? [])
  const reste = $derived(new Map([...(a?.candidates ?? []).filter((k) => k.open_item_id).map((k) => [k.open_item_id!, Math.abs(cent(String(k.amount)) ?? 0)] as const), ...andere.map((p) => [p.open_item_id, Math.abs(cent(String(p.remainder)) ?? 0)] as const)]))
  const posten = $derived(wahl.filter((x) => x.startsWith('posten:')).map((x) => x.slice(7)))
  /** Positive: less than the remainders (the rest stays open or is a fee); negative: more. */
  const diff = $derived(posten.length ? posten.reduce((s, p) => s + (reste.get(p) ?? 0), 0) - offen : 0)

  // The contract leaves the day open: a bought claim, or an advance paid out before the payment arrived.
  const askDay = $derived(a?.payout && (a.payout.contract === 'buys_claim' || (a.payout.contract === 'collects' && customerPaidOn > a.umsatz.posting_date)))

  async function zuordnen() {
    busy = true
    error = null
    warnungen = []
    try {
      const [art, id] = wahl[0].split(':')
      const p: Parameters<typeof command<'bank_transaction.assign'>>[1] =
        art === 'fixkosten' ? { bank_transaction_id: umsatzId, fixkosten_lauf_id: id } : art === 'zahlung' ? { bank_transaction_id: umsatzId, zahlung_buchung_id: id } : art === 'umbuchung' ? { bank_transaction_id: umsatzId, transfer_bank_transaction_id: id } : { bank_transaction_id: umsatzId, posten, difference: diff > 0 ? (differenz === 'bankgebuehr' ? 'bankgebuehr' : 'rest_offen') : undefined, customer_paid_on: customerPaidOn || undefined, receipt_day: (askDay && receiptDay) || undefined }
      const r = await command('bank_transaction.assign', p, { idempotencyKey: crypto.randomUUID() })
      // Rest erlassen: the payment leaves the rest open, then the rest is waived for good. A
      // refused waiver leaves the payment linked and the rest open; its refusal is shown.
      let erlass: unknown = null
      if (diff > 0 && differenz === 'rest_erlassen') {
        await command('open_item.write_off_remainder', { open_item_id: posten[0], date: a!.umsatz.posting_date, lieferant_verzichtet: betrag < 0, business_reason: erlassBetrieblich || undefined }, { begruendung: erlassGrund.trim(), idempotencyKey: crypto.randomUUID() }).catch((e) => (erlass = e))
      }
      toast(t('abgleich.zugeordnet'))
      zaehlen()
      await laden()
      warnungen = r.warnings ?? []
      error = erlass
    } catch (e) {
      error = e
    } finally {
      busy = false
    }
  }

  let notPaid = $state('')
  const unmark = () => anbieter('bank_transaction.unmark_payout', { bank_transaction_id: umsatzId })
  const vorLeistung = (nie: boolean) => anbieter('payment_provider.set_facts', { payment_provider_id: a!.payout!.payment_provider_id, never_before_supply: nie })
  async function anbieter<N extends 'bank_transaction.unmark_payout' | 'bank_transaction.set_not_paid_until' | 'payment_provider.set_contract' | 'payment_provider.set_facts'>(name: N, p: Parameters<typeof command<N>>[1]) {
    busy = true
    error = null
    warnungen = []
    try {
      const r = await command(name, p)
      await laden()
      warnungen = r.warnings ?? []
    } catch (e) {
      error = e
    } finally {
      busy = false
    }
  }

  let loesenFrage = $state(false)
  let begruendung = $state('')
  async function loesen() {
    const r = await command('bank_transaction.unassign', { bank_transaction_id: umsatzId }, { begruendung: begruendung.trim(), idempotencyKey: crypto.randomUUID() })
    toast(t('abgleich.geloest'))
    zaehlen()
    begruendung = ''
    await laden()
    warnungen = r.warnings ?? []
  }

  // The Rückfrage of a Bankumsatz without candidate: typed answers through bank_transaction.clarify.
  let antwort = $state<'kein_beleg' | 'privat' | 'anzahlung' | 'refund_of_payment' | null>(null)
  // The credit refunds an earlier payment without an invoice; a payment in a foreign currency needs the amount in it.
  let refundOf = $state('')
  let refundInCurrency = $state('')
  const refunded = $derived(a?.refundable.find((x) => x.bank_transaction_id === refundOf))
  // "Beleg folgt" for an own Anzahlung paid before the supplier's invoice: booked on the Anzahlung Konto of what is ordered.
  const ARTEN = ['service', 'goods', 'intangible_asset', 'equipment', 'machinery', 'building', 'land'] as const
  let bestellt = $state<(typeof ARTEN)[number]>('service')
  let kats = $state<Kategorie[]>([])
  const eb = $state({ kategorie: '', satz: '', empfaenger: '', zweck: '', begruendung: '' })
  const kat = $derived(kats.find((k) => k.schluessel === eb.kategorie))
  const saetze = $derived(kat ? Object.keys(kat.steuerschluessel) : [])
  function frage(code: string) {
    if (code === 'beleg_folgt') return klaeren('beleg_folgt')
    antwort = code as NonNullable<typeof antwort>
    if (code === 'refund_of_payment') {
      refundOf = a!.refundable.length === 1 ? a!.refundable[0].bank_transaction_id : ''
      refundInCurrency = ''
    }
    if (code === 'kein_beleg' && !kats.length) kategorien(a!.umsatz.posting_date).then((k) => (kats = k.filter((x) => x.richtung === (betrag > 0 ? 'einnahme' : 'ausgabe'))), (e) => (error = e))
  }
  async function klaeren(code: string, e?: SubmitEvent) {
    e?.preventDefault()
    busy = true
    error = null
    try {
      const folgt = code === 'beleg_folgt' || code === 'anzahlung'
      const r = await command('bank_transaction.clarify', {
        bank_transaction_id: umsatzId,
        answer: (code === 'anzahlung' ? 'beleg_folgt' : code) as 'beleg_folgt',
        category: code === 'kein_beleg' ? eb.kategorie : undefined,
        steuersatz: code === 'kein_beleg' && eb.satz ? eb.satz : undefined,
        eigenbeleg: folgt || code === 'refund_of_payment' ? undefined : { rationale: eb.begruendung.trim(), empfaenger: eb.empfaenger.trim(), zweck: eb.zweck.trim() },
        prepayment_for: code === 'anzahlung' ? bestellt : undefined,
        refund_of: code === 'refund_of_payment' ? refundOf : undefined,
        refund_in_currency: code === 'refund_of_payment' && refunded?.currency && cent(refundInCurrency) ? dezimal(cent(refundInCurrency)!) : undefined,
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

<Sheet title={a?.umsatz.name || a?.umsatz.remittance_info || t('abgleich.titel')} sub={a ? `${t(`umsatz.${a.state}` as Key)} · ${t('abgleich.bankumsatz')} · ${datum(a.umsatz.posting_date)}` : undefined} {close} {trail}>
  {#if a}
    <p class="hero betrag" data-testid="umsatz-betrag">{geld(a.umsatz.amount)}</p>

    {#if zugeordnet.length}
      <section aria-labelledby="ab-zu">
        <h3 id="ab-zu">{t('abgleich.zugeordnet_zu')}</h3>
        <ul class="rows">
          {#each zugeordnet as z (z.assignment_id)}
            <li class="row static zuo">
              <span><a href={href(`/auswertungen/journal/${z.buchung_id}`)}>{t('abgleich.buchung', { nr: z.number })}</a>{#if !z.eigene_buchung}<br /><span class="quiet small">{t('abgleich.von_hand')}</span>{/if}</span>
              <span>{#each z.posten as p (p)}<a href={href(`/auswertungen/offene-posten/${p}`, { von: von() })}>{t('abgleich.posten_ansehen')}</a> {/each}</span>
              <span class="betrag">{geld(z.amount)}</span>
            </li>
          {/each}
        </ul>
      </section>
    {/if}

    {#if a.question && a.question.state === 'offen'}
      <div class="naechster attn" role="group" aria-label={t('naechster.label')}>
        <p><span class="label">{t('naechster.label')}</span> {a.question.question}</p>
        {#if a.question.proposal}{@const vs = a.question.proposal}
          <p class="quiet small" data-testid="vorschlag-grund">{t('rueckfrage.vorschlag', { was: (vs.answer === 'beleg_folgt' ? null : vs.kategorie_text) ?? a.question.antworten.find((x) => x.code === vs.answer)?.text ?? vs.answer, grund: vs.reason })}</p>
        {/if}
        {#if a.question.command === 'bank_transaction.clarify'}<div class="actions left">
          {#each a.question.antworten as x (x.code)}<button type="button" class={a.question.proposal?.answer === x.code ? 'btn primary' : 'btn'} aria-pressed={antwort === x.code || a.question.proposal?.answer === x.code} disabled={busy} onclick={() => frage(x.code)}>{x.text}</button>{/each}
          {#if betrag < 0 && a.question.antworten.some((x) => x.code === 'beleg_folgt')}<button type="button" class="btn" aria-pressed={antwort === 'anzahlung'} disabled={busy} onclick={() => frage('anzahlung')}>{t('abgleich.anzahlung')}</button>{/if}
          {#if a.refundable.length}<button type="button" class="btn" aria-pressed={antwort === 'refund_of_payment'} disabled={busy} onclick={() => frage('refund_of_payment')}>{t('abgleich.refund')}</button>{/if}
        </div>{/if}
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
          {:else if antwort === 'refund_of_payment'}
            <fieldset>
              <legend>{t('abgleich.refund.of')}</legend>
              <ul class="rows kandidaten">
                {#each a.refundable as x (x.bank_transaction_id)}
                  <li>
                    <label class="kandidat">
                      <input type="radio" name="refund-of" value={x.bank_transaction_id} bind:group={refundOf} required />
                      <span><span class="strong">{x.name}</span><br /><span class="quiet small">{datum(x.date)} · {t('abgleich.refund.rest', { betrag: geld(x.remainder) })}</span></span>
                      <span class="betrag">{geld(x.amount)}</span>
                    </label>
                  </li>
                {/each}
              </ul>
            </fieldset>
            {#if refunded?.currency}<label class="field"><span>{t('abgleich.refund.currency', { waehrung: refunded.currency, betrag: String(refunded.paid_in_currency) })}</span><input inputmode="decimal" bind:value={refundInCurrency} required data-testid="refund-in-currency" /></label>{/if}
            <p class="quiet">{t('abgleich.refund.l')}</p>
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
      {#if a.case_id}<p><a href={href(`/eingang/${a.case_id}`)}>{t('abgleich.zum_vorgang')}</a></p>{/if}
    {:else if a.question?.answer === 'beleg_folgt'}
      <p class="note">{t('abgleich.beleg_folgt')} <a href="#/startseite/scannen">{t('eingang.hochladen')}</a></p>
    {/if}

    {#if Number(a.offen) !== 0 && !(a.question && a.question.state === 'offen')}
      <section aria-labelledby="ab-kand">
        <h3 id="ab-kand">{t(a.candidates.length ? 'abgleich.kandidaten' : 'abgleich.keine_kandidaten')}</h3>
        <ul class="rows kandidaten">
          {#each a.candidates as k (schluessel(k))}
            {@const key = schluessel(k)}
            <li>
              <label class="kandidat">
                <input type="checkbox" checked={wahl.includes(key)} onchange={(e) => waehlen(key, e.currentTarget.checked)} />
                <span>
                  <span class="strong">{k.text}</span>{#if k.matches}<span class="pill">{t('umsatz.passt')}</span>{/if}<br />
                  <span class="quiet small">{t(ART[k.kind] ?? 'abgleich.art.posten')} · {datum(k.date)} · {k.reasons.map((g) => g.text).join(' · ')}</span>
                </span>
                <span class="betrag">{geld(k.amount)}</span>
              </label>
            </li>
          {/each}
        </ul>
        {#if andere.length}
          <details open={!a.candidates.length}>
            <summary>{t('abgleich.andere', { n: andere.length })}</summary>
            <ul class="rows kandidaten">
              {#each andere as p (p.open_item_id)}
                {@const key = `posten:${p.open_item_id}`}
                <li>
                  <label class="kandidat">
                    <input type="checkbox" checked={wahl.includes(key)} onchange={(e) => waehlen(key, e.currentTarget.checked)} />
                    <span><span class="strong">{p.text}</span><br /><span class="quiet small">{t('abgleich.art.posten')} · {datum(p.date)}</span></span>
                    <span class="betrag">{geld(p.remainder)}</span>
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
                <li><a class="row" href={href('/eingang/neu', { beleg: b.beleg_id, vorgang: b.case_id ?? undefined, umsatz: umsatzId, von: von() })}><span>{b.issuer || t('beleg.nummer', { n: b.number })}</span><span class="quiet">{datum(b.eingang_am)}</span><span class="betrag">{b.brutto != null ? geld(String(b.brutto)) : ''}</span></a></li>
              {/each}
            </ul>
          </details>
        {/if}
        {#if a.payout && a.payout.contract !== 'platform_is_customer' && posten.length}
          <label class="field"><span>{t('abgleich.payout.paid_on', { name: a.payout.name })}</span><input type="date" bind:value={customerPaidOn} max={heute()} data-testid="customer-paid-on" />{#if !a.payout.day_needed}<span class="hint">{t('abgleich.payout.paid_on.hint')}</span>{/if}</label>
          {#if !a.payout.contract && (customerPaidOn || a.payout.never_before_supply === false)}
            <div class="actions left" role="group" aria-label={t('fr.contract', { name: a.payout.name })}><span class="strong">{t('fr.contract', { name: a.payout.name })}</span>{#each ['collects', 'buys_claim', 'platform_is_customer'] as const as c (c)}<button type="button" class="btn small" disabled={busy} onclick={() => anbieter('payment_provider.set_contract', { payment_provider_id: a!.payout!.payment_provider_id, contract: c })}>{t(`fr.contract.${c}`, { name: a.payout.name })}</button>{/each}</div>
          {/if}
          {#if askDay}<label class="field"><span>{t('abgleich.payout.day')}</span><input type="date" bind:value={receiptDay} max={heute()} data-testid="receipt-day" /></label>{/if}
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
            <label class="check"><input type="checkbox" bind:checked={erlassBetrieblich} /><span>{t('abgleich.rest_erlassen.betrieblich')}</span></label>
          {/if}
        {:else if diff < 0}
          <p class="note">{t('abgleich.mehr', { betrag: geld(-diff) })}</p>
        {/if}
      </section>
    {/if}

    {#if a.payout && a.payout.contract !== 'platform_is_customer'}
      <div class="actions left" role="group" aria-label={t('fr.before_supply', { name: a.payout.name })} data-testid="before-supply">
        <span class="strong">{t('fr.before_supply', { name: a.payout.name })}</span>
        {#if a.payout.never_before_supply !== true}<button type="button" class="btn small" disabled={busy} onclick={() => vorLeistung(true)}>{t('fr.before_supply.never')}</button>{/if}
        {#if a.payout.never_before_supply !== false}<button type="button" class="btn small" disabled={busy} onclick={() => vorLeistung(false)}>{t('fr.before_supply.possible')}</button>{/if}
        {#if a.payout.never_before_supply !== null}<span class="quiet">{t(a.payout.never_before_supply ? 'abgleich.payout.never' : 'abgleich.payout.possible')}</span>{/if}
      </div>
    {/if}
    {#if a.payout?.contract === 'buys_claim' && !zugeordnet.length}
      <div class="actions left" data-testid="sold-claim">
        {#if a.payout.buyer_bears_risk !== true}<button type="button" class="btn small" disabled={busy} onclick={() => anbieter('payment_provider.set_facts', { payment_provider_id: a!.payout!.payment_provider_id, buyer_bears_risk: true })}>{t('abgleich.payout.risk', { name: a.payout.name })}</button>{/if}
        <label class="field"><span>{t('abgleich.payout.not_paid', { name: a.payout.name })}</span><input type="date" bind:value={() => notPaid || (a?.payout?.not_paid_until ?? ''), (v) => (notPaid = v)} max={heute()} /></label>
        <button type="button" class="btn small" disabled={busy || !notPaid} onclick={() => anbieter('bank_transaction.set_not_paid_until', { bank_transaction_id: umsatzId, until: notPaid })}>{t('abgleich.payout.save')}</button>
      </div>
    {/if}
    {#if a.payout && !zugeordnet.length}<p><button type="button" class="btn small" disabled={busy} onclick={unmark} data-testid="unmark-payout">{t('abgleich.payout.unmark', { name: a.payout.name })}</button></p>{/if}

    <Warnungen {warnungen} />
    <Refusal {error} />

    <dl class="facts kv">
      <div class="fact"><dt>{t('abgleich.zweck')}</dt><dd>{a.umsatz.remittance_info}</dd></div>
      {#if a.umsatz.iban}<div class="fact"><dt>{t('abgleich.iban')}</dt><dd class="mono">{a.umsatz.iban}</dd></div>{/if}
      <div class="fact"><dt>{t('abgleich.bankkonto')}</dt><dd>{a.bank_account.name}</dd></div>
      <div class="fact"><dt>{t('import.saldo')}</dt><dd class="betrag" data-testid="saldo-danach">{geld(a.balance_after)}</dd></div>
      {#if Number(a.assigned) !== 0 && Number(a.offen) !== 0}<div class="fact"><dt>{t('abgleich.offen')}</dt><dd class="betrag">{geld(a.offen)}</dd></div>{/if}
    </dl>
    <p class="quiet small">{t('abgleich.wie')}</p>
  {:else}
    <Refusal {error} />
  {/if}

  {#snippet foot()}
    {#if a && antwort}
      <button type="button" class="btn" onclick={() => (antwort = null)}>{t('aktion.abbrechen')}</button>
      <button type="submit" form="klaeren" class="btn primary" disabled={busy}>{t('abgleich.klaeren')}</button>
    {:else if a && Number(a.offen) !== 0 && !(a.question && a.question.state === 'offen')}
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
