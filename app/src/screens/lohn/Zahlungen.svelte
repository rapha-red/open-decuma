<script lang="ts">
  // Zahlungen of a payroll month (lohn.zahlungen): what the settled run owes to whom and when, with
  // the rule behind each day. "Als bezahlt vermerken" asks for the day of the payment (never today
  // by default) and posts the payment; "Zurücknehmen" reverses it. The transfer files of the net
  // wages and of the Lohnsteuer are written by the instance; the contributions are copied by hand.
  // Decuma initiates no payment.
  import { command, query, type Schemas } from '../../lib/api'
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
  let z = $state<Schemas['LohnZahlungen'] | null>(null)
  let error = $state<unknown>(null)
  let warnungen = $state<{ code: string; text: string }[]>([])
  let offen = $state('')
  let am = $state('')
  async function laden() {
    try {
      z = await query('lohn.zahlungen', { monat })
    } catch (e) {
      error = e
    }
  }
  laden()
  // The Bankkonto paid from (the payment Buchung and the debtor of the file): asked only when there are several.
  let konten = $state<Schemas['Bankkonto'][]>([])
  let konto = $state('')
  query('bankkonto.liste', {}).then((r) => ((konten = r.bankkonten.filter((k) => !k.geschlossen_am)), (konto ||= konten[0]?.bankkonto_id ?? '')), () => {})
  const bankkonto_id = () => konto || null
  async function vermerken(e: SubmitEvent, p: Posten) {
    e.preventDefault()
    error = null
    try {
      const r = await command('lohn.zahlung_vermerken', { monat, posten: p.schluessel, datum: am, bankkonto_id: bankkonto_id() })
      warnungen = r.warnungen ?? []
      toast(t('lohn.z.vermerkt'))
      offen = ''
      am = ''
      await laden()
    } catch (x) {
      error = x
    }
  }
  async function zuruecknehmen(p: Posten) {
    error = null
    try {
      await command('lohn.zahlung_zuruecknehmen', { lohn_zahlung_id: p.bezahlt!.lohn_zahlung_id })
      warnungen = []
      await laden()
    } catch (x) {
      error = x
    }
  }
  async function datei(gruppe: Schemas['LohnZahlungsgruppe'], ausfuehrung: string) {
    error = null
    try {
      const d = await query('lohn.zahlungsdatei', { monat, gruppe, ausfuehrung, bankkonto_id: bankkonto_id() })
      speichern(new Blob([d.inhalt], { type: 'application/xml' }), d.dateiname)
    } catch (x) {
      error = x
    }
  }
  async function kopieren(p: Posten) {
    try {
      await navigator.clipboard.writeText(Number(p.betrag).toFixed(2).replace('.', ','))
      toast(t('toast.kopiert'))
    } catch {
      /* no clipboard: the amount stays readable */
    }
  }
  const summe = $derived((z?.posten ?? []).reduce((s, p) => s + Math.round(Number(p.betrag) * 100), 0))
  const ersterTag = (g: Schemas['LohnZahlungsgruppe']) => z?.posten.find((p) => p.gruppe === g && !p.bezahlt)?.faellig
</script>

<nav class="monate" aria-label={t('lohn.lauf.monat')}>
  <a class="icon-btn" href={href('/lohn/zahlungen', { monat: naechster(monat, -1) })} aria-label={t('lohn.lauf.vorher')}><Icon name="links" /></a>
  <h2 data-testid="monat">{monatName(monat)}</h2>
  <a class="icon-btn" href={href('/lohn/zahlungen', { monat: naechster(monat, 1) })} aria-label={t('lohn.lauf.nachher')}><Icon name="right" /></a>
</nav>

{#if konten.length > 1}
  <label class="field konto"><span>{t('lohn.z.konto')}</span><select bind:value={konto}>{#each konten as k (k.bankkonto_id)}<option value={k.bankkonto_id}>{k.name}</option>{/each}</select></label>
{/if}
<Refusal {error} />
<Warnungen {warnungen} />

{#if z && !z.abgerechnet}
  <p class="lead">{t('lohn.z.leer', { monat: monatName(monat) })} <a href={href('/lohn/abrechnungen', { monat })}>{t('lohn.z.zur_abrechnung')}</a></p>
{:else if z}
  <ul class="rows zahl" aria-label={t('lohn.z.titel', { monat: monatName(monat) })}>
    {#each z.posten as p (p.schluessel)}
      <li data-testid="zahlung">
        <span>
          <span class="strong">{t(`lohn.z.${p.gruppe}`, { an: p.empfaenger })}</span><br />
          <span class="small quiet">{p.regel}</span>
        </span>
        <span class="wann">
          {#if p.bezahlt}
            <span class="status an">{t('lohn.z.bezahlt', { datum: datum(p.bezahlt.datum) })}</span>
          {:else if p.faellig}
            <span class="status attn">{t('lohn.z.faellig', { datum: datum(p.faellig) })}</span>
          {:else}
            <span class="status">{t('lohn.z.ohne_tag')}</span>
          {/if}
        </span>
        <span class="num amount">{geld(p.betrag)}</span>
        <span class="tun">
          {#if p.bezahlt}
            <button type="button" class="link-btn" onclick={() => zuruecknehmen(p)}>{t('lohn.z.zurueck')}</button>
          {:else if offen === p.schluessel}
            <form class="am" onsubmit={(e) => vermerken(e, p)}>
              <label class="field"><span>{t('lohn.z.am')}</span><input type="date" bind:value={am} required /></label>
              <button class="btn primary">{t('lohn.z.vermerken')}</button>
            </form>
          {:else}
            {#if p.gruppe === 'beitraege'}<button type="button" class="btn" onclick={() => kopieren(p)}>{t('hand.kopieren')}</button>{/if}
            <button type="button" class="btn" onclick={() => ((offen = p.schluessel), (am = ''))}>{t('lohn.z.vermerken')}</button>
          {/if}
        </span>
      </li>
    {/each}
    <li class="summe"><span class="strong">{t('lohn.z.summe')}</span><span></span><span class="num amount">{geld(summe)}</span><span></span></li>
  </ul>

  <section class="block">
    <h2 class="list-head">{t('lohn.z.dateien')}</h2>
    <p class="small quiet">{t('lohn.z.dateien.zeile')}</p>
    <p class="actions left">
      {#each ['nettolohn', 'lohnsteuer'] as const as g (g)}
        {@const tag = ersterTag(g)}
        {#if tag}<button type="button" class="btn" onclick={() => datei(g, tag)}>{t(`lohn.z.datei.${g}`)}</button>{/if}
      {/each}
    </p>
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
