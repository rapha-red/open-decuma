<script lang="ts">
  // Zahlungen of a payroll month (payroll.payments): what the settled run owes to whom and when, with
  // the rule behind each day. "Als bezahlt vermerken" asks for the day of the payment (never today
  // by default) and posts the payment; a Bankumsatz of the same amount is offered to match instead;
  // "Zurücknehmen" reverses it. The transfer files (net wages, Lohnsteuer, contributions without a
  // mandate, purpose changeable per item) are written by the instance. Decuma initiates no payment.
  import { command, query, type QueryResult, type Schemas } from '../../lib/api'
  import { t, datum } from '../../lib/i18n.svelte'
  import { geld } from '../../lib/buch'
  import { href, route } from '../../lib/router.svelte'
  import { toast } from '../../lib/toast.svelte'
  import { speichern } from '../../lib/liste'
  import { dieserMonat, monatName, naechster } from '../../lib/lohn'
  import Refusal from '../../lib/Refusal.svelte'
  import Warnungen from '../../lib/Warnungen.svelte'
  import Icon from '../../lib/Icon.svelte'

  type Posten = Schemas['LohnZahlungsposten']
  const monat = $derived(/^\d{4}-\d{2}$/.test(route.query.monat ?? '') ? route.query.monat : dieserMonat())
  let z = $state<QueryResult<'payroll.payments'> | null>(null)
  let error = $state<unknown>(null)
  let warnungen = $state<{ code: string; text: string }[]>([])
  let offen = $state('')
  let am = $state('')
  // A purpose the person changed, per item; the file takes it instead of the proposal.
  const zwecke = $state<Record<string, string>>({})
  let nichtErzeugt = $state<Schemas['LohnNichtUeberwiesen'][]>([])
  // The Beitragsschätzung of the month, when the settings choose a procedure (also before the run).
  let schaetzung = $state<QueryResult<'contribution_estimate.get'> | null>(null)
  const schaetzen = () => query('contribution_estimate.get', { month: monat }).then((r) => (schaetzung = r), () => {})
  schaetzen()
  async function laden() {
    try {
      z = await query('payroll.payments', { month: monat })
    } catch (e) {
      error = e
    }
  }
  laden()
  // The Bankkonto paid from (the payment Buchung and the debtor of the file): asked only when there are several.
  let konten = $state<Schemas['Bankkonto'][]>([])
  let konto = $state('')
  query('bank_account.list', {}).then((r) => ((konten = r.bank_accounts.filter((k) => !k.geschlossen_am)), (konto ||= konten[0]?.bank_account_id ?? '')), () => {})
  const bankkonto_id = () => konto || null
  async function vermerken(e: SubmitEvent, p: Posten) {
    e.preventDefault()
    error = null
    try {
      const r = await command('payroll.record_payment', { month: monat, posten: p.schluessel, date: am, bank_account_id: bankkonto_id() })
      warnungen = r.warnings ?? []
      toast(t('lohn.z.vermerkt'))
      offen = ''
      am = ''
      await laden()
    } catch (x) {
      error = x
    }
  }
  async function zuordnen(p: Posten) {
    error = null
    try {
      const r = await command('payroll.record_payment', { month: monat, posten: p.schluessel, bank_transaction_id: p.candidate!.bank_transaction_id })
      warnungen = r.warnings ?? []
      toast(t('lohn.z.vermerkt'))
      await laden()
    } catch (x) {
      error = x
    }
  }
  async function zuruecknehmen(p: Posten) {
    error = null
    try {
      await command('payroll.roll_back_payment', { lohn_zahlung_id: p.paid!.lohn_zahlung_id })
      warnungen = []
      await laden()
    } catch (x) {
      error = x
    }
  }
  async function datei(gruppe: Schemas['LohnZahlungsgruppe'], ausfuehrung: string) {
    error = null
    try {
      const verwendungszwecke = Object.fromEntries(Object.entries(zwecke).filter(([, v]) => v.trim()))
      const d = await query('payroll.payment_file', { month: monat, group: gruppe, ausfuehrung, bank_account_id: bankkonto_id(), verwendungszwecke })
      nichtErzeugt = d.nicht_erzeugt
      speichern(new Blob([d.content], { type: 'application/xml' }), d.file_name)
    } catch (x) {
      error = x
    }
  }
  const ersterTag = (g: Schemas['LohnZahlungsgruppe']) => z?.posten.find((p) => p.group === g && !p.paid)?.due
</script>

<nav class="monate" aria-label={t('lohn.lauf.monat')}>
  <a class="icon-btn" href={href('/lohn/zahlungen', { monat: naechster(monat, -1) })} aria-label={t('lohn.lauf.vorher')}><Icon name="links" /></a>
  <h2 data-testid="monat">{monatName(monat)}</h2>
  <a class="icon-btn" href={href('/lohn/zahlungen', { monat: naechster(monat, 1) })} aria-label={t('lohn.lauf.nachher')}><Icon name="right" /></a>
</nav>

{#if konten.length > 1}
  <label class="field konto"><span>{t('lohn.z.konto')}</span><select bind:value={konto}>{#each konten as k (k.bank_account_id)}<option value={k.bank_account_id}>{k.name}</option>{/each}</select></label>
{/if}
<Refusal {error} />
<Warnungen warnungen={[...(z?.warnings ?? []), ...(schaetzung?.warnings ?? []), ...warnungen]} />

{#if schaetzung?.procedure && schaetzung.lines.length}
  <section class="block schaetzung" data-testid="schaetzung">
    <h2 class="list-head">{t('lohn.s.titel')} · {t(`lohn.e.schaetzung.${schaetzung.procedure}`)}</h2>
    <p class="small quiet">{t('lohn.s.zeile')}</p>
    <div class="table">
      <table aria-label={t('lohn.s.titel')}>
        <thead>
          <tr>
            <th scope="col">{t('lohn.s.stelle')}</th>
            <th scope="col">{t('lohn.s.nachweis')}</th>
            <th scope="col" class="num">{t('lohn.s.schaetzung')}</th>
            <th scope="col" class="num">{t('lohn.s.rest_vormonat')}</th>
            <th scope="col" class="num">{t('lohn.s.ist')}</th>
            <th scope="col" class="num">{t('lohn.s.rest')}</th>
          </tr>
        </thead>
        <tbody>
          {#each schaetzung.lines as l (l.einzugsstelle)}
            <tr>
              <td class="first">{l.name}{#if l.note}<br /><span class="small attn">{l.note}</span>{/if}</td>
              <td data-label={t('lohn.s.nachweis')}>{l.beitragsnachweis_due ? datum(l.beitragsnachweis_due) : '–'}</td>
              <td class="num" data-label={t('lohn.s.schaetzung')}>{l.estimate != null ? geld(l.estimate) : '–'}</td>
              <td class="num" data-label={t('lohn.s.rest_vormonat')} data-testid="rest-vormonat">{geld(l.restbeitrag_previous_month)}</td>
              <td class="num" data-label={t('lohn.s.ist')}>{l.actual != null ? geld(l.actual) : '–'}</td>
              <td class="num" data-label={t('lohn.s.rest')}>{l.restbeitrag != null ? geld(l.restbeitrag) : '–'}</td>
            </tr>
          {/each}
        </tbody>
      </table>
    </div>
  </section>
{/if}

{#if z && !z.abgerechnet && schaetzung?.procedure && schaetzung.lines.length}
  <p class="lead"><a href={href('/lohn/abrechnungen', { monat })}>{t('lohn.z.zur_abrechnung')}</a></p>
{:else if z && !z.abgerechnet}
  <p class="lead">{t('lohn.z.leer', { monat: monatName(monat) })} <a href={href('/lohn/abrechnungen', { monat })}>{t('lohn.z.zur_abrechnung')}</a></p>
{:else if z}
  <ul class="rows zahl" aria-label={t('lohn.z.titel', { monat: monatName(monat) })}>
    {#each z.posten as p (p.schluessel)}
      <li data-testid="zahlung">
        <span>
          <span class="strong">{t(`lohn.z.${p.group}`, { an: p.empfaenger })}</span><br />
          <span class="small quiet">{p.rule}</span>
          {#if p.lastschrift}<br /><span class="small">{t('lohn.z.lastschrift')}</span>{/if}
          {#if p.notice && !p.paid}<br /><span class="small attn" data-testid="zahlung-hinweis">{p.notice}</span>{/if}
          {#if p.group === 'beitraege' && !p.paid && !p.lastschrift && p.verwendungszweck}
            <label class="field zweck"><span class="small">{t('lohn.z.zweck')}</span><input value={zwecke[p.schluessel] ?? p.verwendungszweck} oninput={(e) => (zwecke[p.schluessel] = e.currentTarget.value)} maxlength="140" autocomplete="off" /></label>
          {:else if p.verwendungszweck && !p.paid}<br /><span class="small quiet">{t('lohn.z.zweck')}: {p.verwendungszweck}</span>{/if}
        </span>
        <span class="wann">
          {#if p.paid}
            <span class="status an">{t('lohn.z.bezahlt', { datum: datum(p.paid.date) })}</span>
          {:else if p.due}
            <span class="status attn">{t('lohn.z.faellig', { datum: datum(p.due) })}</span>
          {:else}
            <span class="status">{t('lohn.z.ohne_tag')}</span>
          {/if}
        </span>
        <span class="num amount">{geld(p.amount)}</span>
        <span class="tun">
          {#if p.paid}
            <button type="button" class="link-btn" onclick={() => zuruecknehmen(p)}>{t('lohn.z.zurueck')}</button>
          {:else if offen === p.schluessel}
            <form class="am" onsubmit={(e) => vermerken(e, p)}>
              <label class="field"><span>{t('lohn.z.am')}</span><input type="date" bind:value={am} required /></label>
              <button class="btn primary">{t('lohn.z.vermerken')}</button>
            </form>
          {:else}
            {#if p.candidate}<button type="button" class="btn primary" onclick={() => zuordnen(p)}>{t('lohn.z.kandidat', { datum: datum(p.candidate.buchungstag) })}</button>{/if}
            <button type="button" class="btn" onclick={() => ((offen = p.schluessel), (am = ''))}>{t('lohn.z.vermerken')}</button>
          {/if}
        </span>
      </li>
    {/each}
    <li class="summe"><span class="strong">{t('lohn.z.summe')}</span><span></span><span class="num amount">{geld(z!.total)}</span><span></span></li>
  </ul>

  <section class="block">
    <h2 class="list-head">{t('lohn.z.dateien')}</h2>
    <p class="small quiet">{t('lohn.z.dateien.zeile')}</p>
    <p class="actions left">
      {#each ['nettolohn', 'lohnsteuer', 'beitraege'] as const as g (g)}
        {@const tag = ersterTag(g)}
        {#if tag && z.posten.some((p) => p.group === g && !p.paid && !p.lastschrift)}<button type="button" class="btn" onclick={() => datei(g, tag)}>{t(`lohn.z.datei.${g}`)}</button>{/if}
      {/each}
    </p>
    {#each nichtErzeugt as n (n.schluessel)}
      <p class="note attn" data-testid="nicht-erzeugt">{t('lohn.z.nicht_erzeugt', { an: n.empfaenger, grund: n.reason })}</p>
    {/each}
  </section>

  <section class="block">
    <h2 class="list-head">{t('lohn.wer.titel')}</h2>
    <ul class="wer">
      <li>{t('lohn.z.wer.decuma')} <span class="status an">{t('lohn.wer.decuma')}</span></li>
      <li>{t('lohn.z.wer.bank')} <span class="status">{t('lohn.wer.hand')}</span></li>
      <li>{t('lohn.z.wer.vermerk')} <span class="status">{t('lohn.wer.hand')}</span></li>
    </ul>
  </section>
{/if}

<style>
  /* on the phone each value of the Beitragsschätzung names its column */
  @media (max-width: 760px) {
    .schaetzung :global(td[data-label])::before {
      content: attr(data-label) ': ';
      color: var(--ink-2);
    }
  }
  .monate {
    display: flex;
    align-items: center;
    gap: var(--s3);
    margin-bottom: var(--s4);
  }
  .monate h2 {
    margin: 0;
    min-width: 10ch;
    text-align: center;
  }
  .konto {
    max-width: 320px;
    margin-bottom: var(--s4);
  }
  .block {
    margin-top: var(--s6);
  }
  .zahl > li {
    display: grid;
    grid-template-columns: minmax(0, 1.4fr) minmax(0, 1fr) 120px minmax(260px, auto);
    gap: var(--s2) var(--s4);
    align-items: center;
    padding: var(--s3) 0;
    border-bottom: var(--hairline);
  }
  .zahl {
    list-style: none;
    margin: 0;
    padding: 0;
  }
  .tun {
    display: flex;
    flex-wrap: wrap;
    gap: var(--s2);
    justify-content: flex-end;
  }
  .am {
    display: flex;
    flex-wrap: wrap;
    gap: var(--s2);
    align-items: end;
  }
  .summe {
    border-bottom: 0;
  }
  .zweck {
    margin-top: var(--s1);
    max-width: 360px;
  }
  .wer {
    display: grid;
    gap: var(--s1);
    font-size: var(--fs-sm);
    padding: 0;
    list-style: none;
  }
  @media (max-width: 760px) {
    .zahl > li {
      grid-template-columns: minmax(0, 1fr) auto;
    }
    .zahl > li > .wann {
      grid-column: 1;
    }
    .tun {
      grid-column: 1 / -1;
      justify-content: flex-start;
    }
    .summe > span:empty {
      display: none;
    }
  }
</style>
