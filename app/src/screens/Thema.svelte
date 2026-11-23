<script lang="ts">
  // One topic of the questionnaire as a sheet with its own route. Nothing is stored before
  // "Speichern". Values that change from a date ask "Gilt ab" and show the earlier value below.
  import { command, query, type Warnung } from '../lib/api'
  import { t, datum, monat } from '../lib/i18n.svelte'
  import { go } from '../lib/router.svelte'
  import { heute, vortag, type Gruppe, type MandantInfo, type Stand, type Thema } from '../lib/mandant'
  import type { Key } from '../lib/strings'
  import { tip } from '../lib/tip'
  import { toast } from '../lib/toast.svelte'
  import Sheet from '../lib/Sheet.svelte'
  import Refusal from '../lib/Refusal.svelte'
  import Warnungen from '../lib/Warnungen.svelte'
  import Choice from './Choice.svelte'

  let { thema, info, stand, gruppe, geaendert }: { thema: Thema; info: MandantInfo; stand: Stand | null; gruppe: Gruppe; geaendert: () => void } = $props()

  const zurueck = '#/konto/unternehmen'
  const trail = $derived<[string, string][]>([
    [t('konto.titel'), '#/konto/unternehmen'],
    [t(gruppe === 'privat' ? 'konto.tab.privat' : 'konto.tab.unternehmen'), zurueck],
  ])
  // The sheet starts from the values as they are and changes nothing before "Speichern".
  const anfang = () => ({
    ust: (stand?.kleinunternehmer ? 'klein' : 'ja') as 'ja' | 'klein',
    vaz: stand?.voranmeldungszeitraum ?? '',
    art: stand?.besteuerungsart ?? '',
    wj: String(stand?.wirtschaftsjahr_beginn_monat ?? 1),
    person: info.personen[0]?.id ?? '',
    f: {
      anzeigename: info.anzeigename,
      steuernummer: info.steuernummer ?? '',
      ust_idnr: info.ust_idnr ?? '',
      finanzamt: info.finanzamt ?? '',
      registergericht: info.registergericht ?? '',
      registernummer: info.registernummer ?? '',
    },
  })
  const a = anfang()

  // ust and wirtschaftsjahr: appended from a date
  let ust = $state(a.ust)
  let vaz = $state(a.vaz)
  let art = $state(a.art)
  let wjMonat = $state(a.wj)
  let giltAb = $state(heute())
  let frueher = $state<Stand | null>(null)
  $effect(() => {
    if ((thema === 'ust' || thema === 'wirtschaftsjahr') && /^\d{4}-\d{2}-\d{2}$/.test(giltAb))
      query('stammdaten.gueltig', { datum: vortag(giltAb) }).then((r) => (frueher = r), () => (frueher = null))
  })
  let gespeichertAb = $state<string | null>(null)
  let neu = $state<Stand | null>(null)

  // master data changed in place
  let f = $state(a.f)
  let vorname = $state('')
  let nachname = $state('')
  let betrieb = $state('')
  let person = $state(a.person)

  let error = $state<unknown>(null)
  let warnungen = $state<Warnung[] | undefined>()
  let busy = $state(false)

  const leer = (v: string) => (v.trim() === '' ? null : v.trim())
  const FELDER: Record<string, (keyof typeof f)[]> = {
    firma: ['anzeigename', 'steuernummer', 'ust_idnr', 'finanzamt'],
    register: ['registergericht', 'registernummer'],
    personen: ['steuernummer', 'finanzamt'],
  }

  async function speichern(e: SubmitEvent) {
    e.preventDefault()
    busy = true
    error = null
    warnungen = undefined
    try {
      if (thema === 'ust' || thema === 'wirtschaftsjahr') {
        const p: Parameters<typeof command<'stammdaten.ab_setzen'>>[1] = { gueltig_ab: giltAb }
        if (thema === 'ust') {
          if ((ust === 'klein') !== !!stand?.kleinunternehmer || stand?.kleinunternehmer == null) p.kleinunternehmer = ust === 'klein'
          if (ust === 'ja' && vaz && vaz !== stand?.voranmeldungszeitraum) p.voranmeldungszeitraum = vaz as Stand['voranmeldungszeitraum']
          if (ust === 'ja' && art && art !== stand?.besteuerungsart) p.besteuerungsart = art as Stand['besteuerungsart']
        } else if (Number(wjMonat) !== stand?.wirtschaftsjahr_beginn_monat) p.wirtschaftsjahr_beginn_monat = Number(wjMonat)
        if (Object.keys(p).length === 1) return go(zurueck)
        const r = await command('stammdaten.ab_setzen', p)
        warnungen = r.warnungen
        gespeichertAb = giltAb
        neu = await query('stammdaten.gueltig', { datum: giltAb })
        geaendert()
        toast(t('toast.gespeichert'))
        if (!r.warnungen?.length && giltAb <= heute()) go(zurueck)
      } else if (thema === 'betriebe') {
        await command('betrieb.anlegen', { bezeichnung: betrieb.trim(), person_id: person })
        betrieb = ''
        geaendert()
        toast(t('toast.gespeichert'))
      } else {
        if (thema === 'personen' && vorname.trim()) {
          await command('person.anlegen', { vorname: vorname.trim(), nachname: nachname.trim() })
          vorname = nachname = ''
        }
        const vorher = Object.fromEntries(FELDER[thema].map((k) => [k, k === 'anzeigename' ? info.anzeigename : (info[k] ?? null)]))
        const nachher = Object.fromEntries(FELDER[thema].map((k) => [k, k === 'anzeigename' ? f.anzeigename.trim() : leer(f[k])]))
        if (JSON.stringify(vorher) !== JSON.stringify(nachher)) {
          const r = await command('stammdaten.setzen', nachher as never)
          warnungen = r.warnungen
          // A change in place can be taken back: the earlier values are set again.
          toast(t('toast.gespeichert'), () => command('stammdaten.setzen', vorher as never).then(geaendert))
        } else toast(t('toast.gespeichert'))
        geaendert()
        if (!warnungen?.length) go(zurueck)
      }
    } catch (err) {
      error = err
    } finally {
      busy = false
    }
  }

  const vazText = (v: Stand['voranmeldungszeitraum'] | undefined) => (v ? t(`wert.vaz.${v}` as Key) : t('wert.offen'))
  const artText = (v: Stand['besteuerungsart'] | undefined) => (v ? t(`wert.besteuerung.${v}` as Key) : t('wert.offen'))
  const wjText = (m: number | null | undefined) => (m == null ? t('wert.offen') : m === 1 ? t('wert.kalenderjahr') : t('wert.wj_ab', { monat: monat(m) }))
  const ustText = (st: Stand | null) => (st?.kleinunternehmer ? t('wert.kleinunternehmer') : [artText(st?.besteuerungsart), vazText(st?.voranmeldungszeitraum)].join(', '))
</script>

<Sheet title={t(`thema.${thema}` as Key)} sub={t(`thema.${thema}.sub` as Key)} close={zurueck} {trail}>
  <form id="thema-form" onsubmit={speichern}>
    {#if thema === 'ust'}
      <Choice
        name="ust"
        frage={t('frage.ust')}
        bind:value={ust}
        options={[
          ['ja', t('antwort.ust.ja'), null],
          ['klein', t('antwort.ust.klein'), 'folge.kleinunternehmer'],
        ]}
      />
      {#if ust === 'ja'}
        <Choice
          name="vaz"
          frage={t('frage.vaz')}
          bind:value={vaz}
          ueblich="quartal"
          ueblichQuelle="folge.vaz.quartal"
          options={[
            ['monat', t('wert.vaz.monat'), 'folge.vaz.monat'],
            ['quartal', t('wert.vaz.quartal'), 'folge.vaz.quartal'],
            ['befreit', t('wert.vaz.befreit'), 'folge.vaz.befreit'],
          ]}
        />
        <Choice
          name="art"
          frage={t('frage.besteuerung')}
          bind:value={art}
          ueblich="soll"
          ueblichQuelle="folge.besteuerung.soll"
          options={[
            ['soll', t('wert.besteuerung.soll'), 'folge.besteuerung.soll'],
            ['ist', t('wert.besteuerung.ist'), 'folge.besteuerung.ist'],
          ]}
        />
      {/if}
    {:else if thema === 'wirtschaftsjahr'}
      <div class="field">
        <label for="wj">{t('frage.wirtschaftsjahr')}</label>
        <select id="wj" bind:value={wjMonat}>
          {#each Array.from({ length: 12 }, (_, i) => i + 1) as m}<option value={String(m)}>{m === 1 ? `${monat(1)} (${t('wert.kalenderjahr')})` : monat(m)}</option>{/each}
        </select>
      </div>
    {:else if thema === 'firma' || thema === 'register' || thema === 'personen'}
      {#if thema === 'personen'}
        <h3>{t('fakt.personen')}</h3>
        <ul class="plain">{#each info.personen as p (p.id)}<li>{p.vorname} {p.nachname}</li>{/each}</ul>
        {#if gruppe === 'privat' && info.personen.length === 1}
          <fieldset>
            <legend use:tip={t('personen.zweite.tip')}>{t('personen.zweite')}</legend>
            <div class="field"><label for="p-vor">{t('feld.vorname')}</label><input id="p-vor" bind:value={vorname} autocomplete="off" /></div>
            <div class="field"><label for="p-nach">{t('feld.nachname')}</label><input id="p-nach" bind:value={nachname} autocomplete="off" /></div>
          </fieldset>
        {/if}
      {/if}
      {#each FELDER[thema] as k (k)}
        <div class="field">
          <label for={`f-${k}`} use:tip={t(`feld.${k}.tip` as Key)}>{t(`feld.${k}` as Key)}</label>
          <input id={`f-${k}`} bind:value={f[k]} autocomplete="off" required={k === 'anzeigename'} />
        </div>
      {/each}
    {:else if thema === 'betriebe'}
      <ul class="plain">{#each info.betriebe as b (b.id)}<li>{b.bezeichnung}</li>{:else}<li class="quiet">{t('wert.keine')}</li>{/each}</ul>
      <h3>{t('betriebe.neu')}</h3>
      <div class="field"><label for="b-name">{t('feld.bezeichnung')}</label><input id="b-name" bind:value={betrieb} required autocomplete="off" /></div>
      {#if info.personen.length > 1}
        <div class="field">
          <label for="b-person">{t('feld.person')}</label>
          <select id="b-person" bind:value={person}>{#each info.personen as p (p.id)}<option value={p.id}>{p.vorname} {p.nachname}</option>{/each}</select>
        </div>
      {/if}
    {/if}

    {#if thema === 'ust' || thema === 'wirtschaftsjahr'}
      <div class="field">
        <label for="gilt-ab" use:tip={t('feld.gilt_ab.tip')}>{t('feld.gilt_ab')}</label>
        <input id="gilt-ab" type="date" bind:value={giltAb} required />
      </div>
      <section class="verlauf" aria-labelledby="verlauf-h">
        <h3 id="verlauf-h">{t('verlauf.titel')}</h3>
        <ul class="plain">
          {#if gespeichertAb && neu}
            <li>{t('verlauf.ab', { datum: datum(gespeichertAb) })}: {thema === 'ust' ? ustText(neu) : wjText(neu.wirtschaftsjahr_beginn_monat)}</li>
          {/if}
          {#if frueher}
            <li>{t('verlauf.bis', { datum: datum(vortag(gespeichertAb ?? giltAb)) })}: {thema === 'ust' ? ustText(frueher) : wjText(frueher.wirtschaftsjahr_beginn_monat)}</li>
          {/if}
        </ul>
      </section>
    {/if}
    <Warnungen {warnungen} />
    <Refusal {error} />
  </form>
  {#snippet foot()}
    <a class="btn" href={zurueck}>{t('aktion.abbrechen')}</a>
    <button class="btn primary" form="thema-form" disabled={busy}>{t('aktion.speichern')}</button>
  {/snippet}
</Sheet>
