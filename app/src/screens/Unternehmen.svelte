<script lang="ts">
  // Konto > Unternehmen: the company card with what is still missing, the questionnaire as
  // topics, Daten and the Mandanten of the Account. Every fact and topic opens its sheet.
  import Glosse from '../lib/Glosse.svelte'
  import { query } from '../lib/api'
  import { app, flag, verwaltet } from '../lib/app.svelte'
  import { t, monat } from '../lib/i18n.svelte'
  import { bereitschaft, gruppe, heute, themaVon, themen, THEMEN, type Bereitschaft, type MandantInfo, type Stand, type Thema } from '../lib/mandant'
  import { seg } from '../lib/router.svelte'
  import type { Key } from '../lib/strings'
  import { tip } from '../lib/tip'
  import Naechster from '../lib/Naechster.svelte'
  import KeinMandant from '../lib/KeinMandant.svelte'
  import Refusal from '../lib/Refusal.svelte'
  import Icon from '../lib/Icon.svelte'
  import ThemaSheet from './Thema.svelte'
  import Mandanten from './Mandanten.svelte'
  import Daten from './Daten.svelte'
  import Umstieg from './Umstieg.svelte'
  import Haushalt from './Haushalt.svelte'
  import Bank from './Bank.svelte'
  import BankWahl from './BankWahl.svelte'
  import Doppelt from './Doppelt.svelte'
  import { startbar } from '../lib/bankzugang'
  import ElsterZertifikat from './ElsterZertifikat.svelte'
  import Email from './Email.svelte'
  import { toast } from '../lib/toast.svelte'
  import Klein from '../lib/Klein.svelte'

  let { info, error, neu }: { info: MandantInfo | null; error: unknown; neu: () => void } = $props()

  const s = $derived(seg())
  let stand = $state<Stand | null>(null)
  let bereit = $state<Bereitschaft[]>([])
  let fehler = $state<unknown>(null)
  function laden() {
    if (!app.mandant) return
    Promise.all([query('master_data.valid', { date: heute() }), bereitschaft()]).then(
      ([st, b]) => ((stand = st), (bereit = b)),
      (e) => (fehler = e),
    )
  }
  laden()
  let adresse = $state<string | null>(null)
  const adresseLaden = () => app.mandant && query('email_inbound.get', {}).then((e) => (adresse = e.address ?? null), () => {})
  adresseLaden()
  const kopieren = async () => {
    await navigator.clipboard.writeText(adresse ?? '').catch(() => {})
    toast(t('toast.kopiert'))
  }

  const g = $derived(info ? gruppe(info) : 'firma')
  const fehlt = (feld: string) => bereit.flatMap((b) => b.missing).find((f) => f.feld === feld)?.text
  const erstes = $derived(bereit.find((b) => !b.ready && b.missing.length))

  const wj = (m: number | null | undefined) => (m == null ? null : m === 1 ? t('wert.kalenderjahr') : t('wert.wj_ab', { monat: monat(m) }))
  const vaz = (st: Stand | null) => (st?.kleinunternehmer ? t('wert.kleinunternehmer') : st?.voranmeldungszeitraum ? t(`wert.vaz.${st.voranmeldungszeitraum}` as Key) : null)
  const art = (st: Stand | null) => (st?.kleinunternehmer ? t('wert.kleinunternehmer') : st?.besteuerungsart ? t(`wert.besteuerung.${st.besteuerungsart}` as Key) : null)
  const register = $derived(info?.registernummer ? [info.registergericht, info.registernummer].filter(Boolean).join(', ') : null)
  const personen = $derived(info?.persons.map((p) => `${p.first_name} ${p.last_name}`).join(', ') || null)

  /** label key, value, field for the explanation when missing, topic */
  const facts = $derived.by((): [Key, string | null | undefined, string, Thema][] => {
    if (!info) return []
    if (g === 'privat')
      return [
        ['fakt.personen', personen, 'personen', 'personen'],
        ['fakt.veranlagung', info.persons.length === 2 ? t('wert.zusammen') : info.persons.length ? t('wert.einzeln') : null, 'personen', 'personen'],
        ['fakt.steuernummer', info.steuernummer, 'steuernummer', 'personen'],
        ['fakt.finanzamt', info.finanzamt, 'finanzamt', 'personen'],
        ['fakt.betriebe', info.betriebe.map((b) => b.name).join(', ') || t('wert.keine'), 'betriebe', 'betriebe'],
        // with a Betrieb the household is an Unternehmer: its Umsatzsteuer
        ...(info.betriebe.length
          ? ([
              ['fakt.besteuerungsart', art(stand), 'besteuerungsart', 'ust'],
              ['fakt.vaz', vaz(stand), 'voranmeldungszeitraum', 'ust'],
            ] as [Key, string | null | undefined, string, Thema][])
          : []),
      ]
    const f: [Key, string | null | undefined, string, Thema][] = []
    if (g !== 'selbst') f.push(['fakt.rechtsform', info.rechtsform && t(`rf.${info.rechtsform}` as Key), 'rechtsform', 'rechtsform'])
    f.push(
      ['fakt.steuernummer', info.steuernummer, 'steuernummer', themaVon('steuernummer', g)],
      ['fakt.ust_idnr', info.ust_idnr, 'ust_idnr', themaVon('ust_idnr', g)],
    )
    if (g !== 'selbst') f.push(['fakt.register', register, 'registernummer', 'register'])
    f.push(['fakt.finanzamt', info.finanzamt, 'finanzamt', themaVon('finanzamt', g)])
    f.push(['fakt.besteuerungsart', art(stand), 'besteuerungsart', 'ust'])
    f.push(['fakt.vaz', vaz(stand), 'voranmeldungszeitraum', 'ust'])
    if (g === 'selbst') f.push(['fakt.inhaber', personen, 'personen', 'personen'])
    else f.push(['fakt.wirtschaftsjahr', wj(stand?.wirtschaftsjahr_beginn_monat), 'wirtschaftsjahr_beginn_monat', 'wirtschaftsjahr'])
    return f
  })

  const themaWert = (th: Thema): string => {
    if (!info) return ''
    if (th === 'rechtsform') return info.rechtsform ? t(`rf.${info.rechtsform}` as Key) : t('wert.offen')
    if (th === 'ust') return [art(stand), vaz(stand)].filter(Boolean).join(', ') || t('wert.offen')
    if (th === 'wirtschaftsjahr') return wj(stand?.wirtschaftsjahr_beginn_monat) ?? t('wert.offen')
    if (th === 'firma') return [info.display_name, info.steuernummer].filter(Boolean).join(', ')
    if (th === 'register') return register ?? t('wert.offen')
    if (th === 'personen') return personen ?? t('wert.offen')
    if (th === 'gesellschafter') return t('gs.wert')
    return info.betriebe.map((b) => b.name).join(', ') || t('wert.keine')
  }
  const alle = $derived(info ? themen(info) : THEMEN[g])
  const isThema = (x: string | undefined): x is Thema => !!x && alle.includes(x as Thema)
  const geaendert = () => (neu(), laden())
</script>

{#if !app.mandant}
  <KeinMandant />
{:else}
  <Refusal error={error ?? fehler} />
  {#if info}
    <div class="konto-grid">
      <div>
        <article class="card" aria-labelledby="card-name">
          <h2 id="card-name" class="card-name">{info.display_name}</h2>
          <p class="quiet">{t(info.rechtsform ? (`rf.${info.rechtsform}` as Key) : (`gruppe.${g}` as Key))}</p>
          <dl class="facts">
            {#each facts as [label, value, feld, thema] (label)}
              <div class="fact">
                <dt><Glosse text={t(label)} gross /></dt>
                <!-- the value, or a dash; what to enter is the link's tooltip, never the value -->
                <dd class:missing={!value}>{#if value}<a href={`#/konto/unternehmen/${thema}`}>{value}</a>{:else}<a href={`#/konto/unternehmen/${thema}`} use:tip={fehlt(feld) || t(`leer.${feld}` as Key)}>–<span class="sr"> {fehlt(feld) || t(`leer.${feld}` as Key)}</span></a>{/if}</dd>
              </div>
            {/each}
          </dl>
          {#if bereit.length}
            <ul class="bereit">
              {#each bereit as b (b.meldung)}
                {@const ja = b.meldung === 'jahresabschluss'}
                {@const was = b.missing.map((f) => (/[.!?]$/.test(f.text) ? f.text : `${f.text}.`)).join(' ')}
                {@const meldung = ja ? '' : t(`meldung.${b.meldung}` as Key)}
                <li class:attn={!b.ready} data-testid={'bereit-' + b.meldung}>
                  <Glosse text={b.ready ? t(ja ? 'bereit.ja.jahresabschluss' : 'bereit.ja', { meldung }) : b.missing.length ? t(ja ? 'bereit.fehlt.jahresabschluss' : 'bereit.fehlt', { meldung, was }) : b.reason || b.next_step} />
                </li>
              {/each}
            </ul>
          {/if}
          {#if adresse}<p class="actions left"><span class="quiet">{t('email.karte')}</span> <code>{adresse}</code><button type="button" class="link-btn" onclick={kopieren}>{t('aktion.kopieren')}</button></p>{/if}
          {#if g !== 'privat'}<Klein />{/if}
        </article>
        {#if erstes}
          <Naechster text={erstes.next_step ?? erstes.missing[0].text} action={t('naechster.eintragen')} href={`#/konto/unternehmen/${themaVon(erstes.missing[0].feld, g)}`} attn />
        {:else if bereit[0]?.next_step && bereit[0].next_step !== bereit[0].reason}
          <Naechster text={bereit[0].next_step} />
        {/if}
      </div>
      <div>
        <h2 class="list-head">{t('konto.fragebogen')}</h2>
        <ul class="rows">
          {#each alle as th (th)}
            <li>
              <a class="row" href={`#/konto/unternehmen/${th}`}>
                <span class="row-label" use:tip={t(`thema.${th}.tip` as Key)}><Glosse text={t(`thema.${th}` as Key)} imLink gross /></span>
                <span class="row-value"><Glosse text={themaWert(th)} imLink gross /></span>
                <Icon name="right" size={16} />
              </a>
            </li>
          {/each}
          {#if info.mandantenart === 'natuerliche_person'}
            <li><a class="row" href="#/konto/unternehmen/haushalt"><span class="row-label">{t('hh.titel')}</span><span class="row-value">{t('hh.wert', { p: info.persons.length, b: info.betriebe.length })}</span><Icon name="right" size={16} /></a></li>
          {/if}
          {#if flag('eric')}
            <li data-flag="eric">
              <a class="row" href="#/konto/unternehmen/elster">
                <span class="row-label" use:tip={t('flag.eric.tip')}>{t('flag.eric.label')}</span>
                <span class="row-value">{t('flag.eric.wert')}</span>
                <Icon name="right" size={16} />
              </a>
            </li>
          {/if}
        </ul>
        {#if g !== 'privat'}
          <h2 class="list-head">{t('konto.verbindungen')}</h2>
          <ul class="rows">
            <li><a class="row" href="#/konto/unternehmen/bank"><span class="row-label">{t('bank.titel')}</span><span class="row-value">{t('bank.wert')}</span><Icon name="right" size={16} /></a></li>
            <li><a class="row" href="#/konto/unternehmen/email"><span class="row-label">{t('email.titel')}</span><span class="row-value">{adresse ?? t('email.wert.ohne')}</span><Icon name="right" size={16} /></a></li>
          </ul>
        {/if}
        <h2 class="list-head">{t('konto.daten_mandanten')}</h2>
        <ul class="rows">
          <li><a class="row" href="#/konto/unternehmen/daten"><span class="row-label">{t('daten.titel')}</span><span class="row-value">{t('daten.wert')}</span><Icon name="right" size={16} /></a></li>
          <li><a class="row" href="#/konto/unternehmen/mandanten"><span class="row-label">{t('mandanten.titel')}</span><span class="row-value">{t('mandanten.wert', { n: app.mandanten.length })}</span><Icon name="right" size={16} /></a></li>
        </ul>
      </div>
    </div>
  {/if}
{/if}

<!-- the sheets of a Mandant's data open only with one; without, the next step above is the one line -->
{#if s[2] === 'mandanten'}
  <Mandanten neu={s[3] === 'neu'} />
{:else if s[2] === 'bank' && s[3] === 'verbinden' && app.mandant && startbar()}
  <BankWahl />
{:else if s[2] === 'bank' && s[3] === 'doppelt' && app.mandant && verwaltet()}
  <Doppelt id={s[4]} />
{:else if s[2] === 'bank' && app.mandant}
  <Bank />
{:else if s[2] === 'elster' && app.mandant && flag('eric')}
  <ElsterZertifikat />
{:else if s[2] === 'email' && app.mandant}
  <Email geaendert={adresseLaden} />
{:else if s[2] === 'daten' && info}
  <Daten {info} />
{:else if s[2] === 'umstieg' && app.mandant}
  <Umstieg schritt={s[3]} />
{:else if s[2] === 'haushalt' && info}
  <Haushalt {info} />
{:else if info && stand && isThema(s[2])}
  <!-- the sheet starts from the values as they are, so it waits for them -->
  {#key s[2]}<ThemaSheet thema={s[2]} {info} {stand} gruppe={g} {geaendert} />{/key}
{/if}
