<script lang="ts">
  // Beschäftigte: the Arbeitnehmer of the Betrieb with their newest state, "Person anlegen" as a
  // form in the order the calculation needs the answers, the detail with every state and the
  // Austritt, and the Krankenkassen as Einzugsstellen. Nothing is preselected that the person
  // has to answer (status of a Geschäftsführer, where it comes from).
  import { command, hochladen, query, type Schemas } from '../../lib/api'
  import { t, datum } from '../../lib/i18n.svelte'
  import type { Key } from '../../lib/strings'
  import { eingabe, geld, shownNumber, typedNumber as zahl } from '../../lib/buch'
  import { go } from '../../lib/router.svelte'
  import { toast } from '../../lib/toast.svelte'
  import { tip } from '../../lib/tip'
  import { aktuell, monatsende, dieserMonat, type Arbeitnehmer } from '../../lib/lohn'
  import { heute } from '../../lib/mandant'
  import Sheet from '../../lib/Sheet.svelte'
  import Refusal from '../../lib/Refusal.svelte'
  import Warnungen from '../../lib/Warnungen.svelte'
  import Icon from '../../lib/Icon.svelte'
  import Elstam from './Elstam.svelte'
  import NichtUnterstuetzt from './NichtUnterstuetzt.svelte'

  let { id }: { id?: string } = $props()
  const ZU = '/lohn/beschaeftigte'
  let liste = $state<Arbeitnehmer[]>([])
  let kassen = $state<Schemas['KrankenkasseZeile'][]>([])
  let error = $state<unknown>(null)
  let warnungen = $state<{ code: string; text: string }[]>([])
  let geladen = $state(false)
  async function laden() {
    try {
      const [a, k] = await Promise.all([query('employee.list', {}), query('krankenkasse.list', {})])
      liste = a.employee
      kassen = k.krankenkassen
    } catch (e) {
      error = e
    } finally {
      geladen = true
    }
  }
  laden()
  const person = $derived(liste.find((a) => a.employee_id === id))
  const kasse = (k?: string | null) => kassen.find((x) => x.krankenkasse_id === k)?.name ?? ''

  // ---- Person anlegen ----
  const leer = () => ({
    art: 'angestellte' as Schemas['Stand']['kind'],
    name: '',
    beginn: heute(),
    arbeitslohn: '',
    steuerklasse: '1',
    kinderfreibetraege: '0',
    konfession: '',
    kappung: false,
    elstam: heute(),
    kv: 'pflicht' as Schemas['Krankenversicherung'],
    kasse: '',
    rv: true,
    av: true,
    kinderlos: false,
    kinder: '0',
    basis: '',
    iban: '',
    beschaeftigter: '',
    uv: '',
    herkunft: '',
    befreit: false,
    anschrift: '',
    geburtsdatum: '',
    vnr: '',
    idnr: '',
    bescheidDatum: '',
  })
  let bescheidDatei = $state<FileList | null>(null)
  /** The Bescheid of the Statusfeststellung as Beleg: stored, delivered, done without a Buchung. */
  async function bescheidAblegen(): Promise<string | null> {
    const f = bescheidDatei?.[0]
    if (!f) return null
    const r = await command('beleg.deliver', { pages: [(await hochladen(f)).hash], channel: 'app' }, { idempotencyKey: crypto.randomUUID() })
    if (r.case_id) await command('case.resolve_without_buchung', { case_id: r.case_id, reason: 'kein_geschaeftsvorfall', note: 'Bescheid der Statusfeststellung (§ 7a SGB IV), Unterlage der Lohnabrechnung' })
    return r.beleg_id
  }
  let f = $state(leer())
  let fehler = $state<unknown>(null)
  let busy = $state(false)
  $effect(() => {
    // A Geschäftsführer and a Minijob have no answer taken over from another kind.
    if (f.art === 'minijob') f.kv = 'pflicht'
  })
  async function anlegen(e: SubmitEvent) {
    e.preventDefault()
    busy = true
    fehler = null
    const gf = f.art === 'geschaeftsfuehrer'
    try {
      const bescheid = gf && f.herkunft === 'bescheid' ? { date: f.bescheidDatum, beschaeftigter: f.beschaeftigter === 'ja', beleg_id: await bescheidAblegen() } : null
      const r = await command('employee.create', {
        name: f.name.trim(),
        valid_from: f.beginn,
        stand: {
          kind: f.art,
          start: f.beginn,
          arbeitslohn: zahl(f.arbeitslohn),
          elstam_abgerufen_am: f.elstam,
          lohnsteuer: {
            steuerklasse: +f.steuerklasse,
            kinderfreibetraege: zahl(f.kinderfreibetraege) || '0',
            konfession: f.konfession ? (f.konfession as Schemas['Konfession']) : null,
            kirchensteuer_kappung: !!f.konfession && f.kappung,
            private_basisbeitraege_monat: f.kv === 'privat' ? zahl(f.basis) || '0' : '0',
          },
          sv: {
            krankenversicherung: f.kv,
            rentenversicherung: f.art === 'minijob' ? !f.befreit : f.rv,
            arbeitslosenversicherung: f.art === 'minijob' ? false : f.av,
            kinderlos_ueber_23: f.kinderlos,
            kinder_unter_25: +f.kinder || 0,
            ...(gf ? { beschaeftigter: f.beschaeftigter === 'ja' } : {}),
          },
          krankenkasse_id: f.kv === 'pflicht' && f.art !== 'minijob' ? f.kasse || null : null,
          status_origin: gf ? f.herkunft || null : null,
          uv_insured: gf && f.beschaeftigter === 'nein' && f.uv ? f.uv === 'ja' : null,
          von_rv_befreit: f.art === 'minijob' && f.befreit,
          date_of_birth: f.geburtsdatum || null,
          postal_address: f.anschrift.trim() || null,
          versicherungsnummer: f.vnr.trim() || null,
          identifikationsnummer: f.idnr.trim() || null,
          statusfeststellung: bescheid,
        },
      })
      // The payee account is administration: its own Command.
      if (f.iban.trim()) await command('employee.set_bank_details', { employee_id: r.employee_id, iban: f.iban.trim() })
      warnungen = r.warnings ?? []
      toast(t('lohn.p.angelegt'))
      f = leer()
      await laden()
      go(ZU + '/' + r.employee_id)
    } catch (x) {
      fehler = x
    } finally {
      busy = false
    }
  }

  /** The stored state without the bank account (employee.update refuses it; it stays). */
  const ohneIban = <T extends object>(s: T): T => Object.fromEntries(Object.entries(s).filter(([k]) => k !== 'iban')) as T

  // ---- Austritt: at the end of a month (an exit inside a month is not settled) ----
  let austritt = $state(dieserMonat())
  async function austreten(e: SubmitEvent) {
    e.preventDefault()
    if (!person) return
    busy = true
    fehler = null
    const ende = monatsende(austritt)
    const ab = new Date(ende + 'T00:00:00Z')
    ab.setUTCDate(ab.getUTCDate() + 1)
    try {
      await command('employee.update', { employee_id: person.employee_id, valid_from: ab.toISOString().slice(0, 10), stand: { ...ohneIban(aktuell(person)), end: ende } })
      toast(t('lohn.p.austritt.ok', { datum: datum(ende) }))
      await laden()
    } catch (x) {
      fehler = x
    } finally {
      busy = false
    }
  }

  // ---- Krankenkasse ----
  const kkLeer = () => ({ name: '', betriebsnummer: '', sitz_land: '', zusatzbeitragssatz: '', umlagesatz_u1: '', umlagesatz_u2: '', iban: '', lastschriftmandat: false, knappschaft: false, valid_from: `${heute().slice(0, 4)}-01-01` })
  let kk = $state(kkLeer())
  let kkFehler = $state<unknown>(null)
  async function kasseAnlegen(e: SubmitEvent) {
    e.preventDefault()
    kkFehler = null
    try {
      await command('krankenkasse.create', { ...kk, iban: kk.iban.trim() || null, sitz_land: kk.sitz_land.trim().toUpperCase(), zusatzbeitragssatz: zahl(kk.zusatzbeitragssatz), umlagesatz_u1: zahl(kk.umlagesatz_u1), umlagesatz_u2: zahl(kk.umlagesatz_u2) })
      toast(t('lohn.kk.angelegt'))
      kk = kkLeer()
      await laden()
    } catch (x) {
      kkFehler = x
    }
  }
  const prozent = (v: string | number) => shownNumber(v) + ' %'
</script>

<Refusal {error} />
<Warnungen {warnungen} />
{#if geladen && !error}
  {#if liste.length}
    <div class="table">
      <table aria-label={t('lohn.tab.beschaeftigte')}>
        <thead>
          <tr>
            <th scope="col">{t('lohn.p.name')}</th>
            <th scope="col">{t('lohn.p.art')}</th>
            <th scope="col">{t('lohn.p.klasse')}</th>
            <th scope="col">{t('lohn.p.kasse')}</th>
            <th scope="col">{t('lohn.p.beginn')}</th>
            <th scope="col" class="num">{t('lohn.p.arbeitslohn')}</th>
          </tr>
        </thead>
        <tbody>
          {#each liste as a (a.employee_id)}
            {@const s = aktuell(a)}
            <tr>
              <td class="first"><a href={'#' + ZU + '/' + a.employee_id}>{a.name}</a> <span class="mono quiet">{a.personalnummer}</span></td>
              <td>{t(`lohn.art.${s.kind}` as Key)}{#if s.end}{' · '}{t('lohn.p.bis', { datum: datum(s.end) })}{/if}</td>
              <td>{s.kind === 'minijob' ? '–' : s.lohnsteuer.steuerklasse}</td>
              <td>{s.kind === 'minijob' ? t('lohn.minijobzentrale') : kasse(s.krankenkasse_id) || t(`lohn.kv.${s.sv.krankenversicherung}` as Key)}</td>
              <td>{datum(s.start)}</td>
              <td class="num amount">{geld(s.arbeitslohn)}</td>
            </tr>
          {/each}
        </tbody>
      </table>
    </div>
  {:else}
    <p class="lead">{t('lohn.p.leer')}</p>
  {/if}
  <p class="actions left"><a class="btn primary" href={'#' + ZU + '/neu'}><Icon name="plus" size={16} /> {t('lohn.p.neu')}</a></p>

  <section class="block">
    <h2 class="list-head">{t('lohn.kk.titel')}</h2>
    <p class="small quiet">{t('lohn.kk.zeile')}</p>
    {#if kassen.length}
      <ul class="rows">
        {#each kassen as k (k.krankenkasse_id)}
          <li class="row static kk"><span>{k.name} <span class="mono quiet">{k.betriebsnummer}</span></span><span class="small quiet">{t('lohn.kk.saetze', { zb: prozent(k.zusatzbeitragssatz), u1: prozent(k.umlagesatz_u1), u2: prozent(k.umlagesatz_u2), datum: datum(k.valid_from) })} · {k.lastschriftmandat ? t('lohn.kk.weg.lastschrift') : k.knappschaft ? 'Minijob-Zentrale' : k.iban || t('lohn.kk.weg.ohne')}</span></li>
        {/each}
      </ul>
    {/if}
    <details>
      <summary>{t('lohn.kk.neu')}</summary>
      <Refusal error={kkFehler} />
      <form class="raster" onsubmit={kasseAnlegen}>
        <label class="field"><span>{t('lohn.kk.name')}</span><input bind:value={kk.name} required autocomplete="off" /></label>
        <label class="field"><span>{t('lohn.kk.bnr')}</span><input bind:value={kk.betriebsnummer} required inputmode="numeric" autocomplete="off" class="mono" /></label>
        <label class="field"><span>{t('lohn.kk.land')}</span><input bind:value={kk.sitz_land} required maxlength="2" placeholder="NW" autocomplete="off" /></label>
        <label class="field"><span>{t('lohn.kk.zb')}</span><input bind:value={kk.zusatzbeitragssatz} required inputmode="decimal" autocomplete="off" /></label>
        <label class="field"><span>{t('lohn.kk.u1')}</span><input bind:value={kk.umlagesatz_u1} required inputmode="decimal" autocomplete="off" /></label>
        <label class="field"><span>{t('lohn.kk.u2')}</span><input bind:value={kk.umlagesatz_u2} required inputmode="decimal" autocomplete="off" /></label>
        <label class="field"><span>{t('lohn.kk.iban')}</span><input bind:value={kk.iban} autocomplete="off" class="mono" disabled={kk.lastschriftmandat || kk.knappschaft} /></label>
        <label class="check"><input type="checkbox" bind:checked={kk.lastschriftmandat} /> <span>{t('lohn.kk.lastschrift')}</span></label>
        <label class="check"><input type="checkbox" bind:checked={kk.knappschaft} /> <span>{t('lohn.kk.knappschaft')}</span></label>
        <label class="field"><span>{t('lohn.gueltig_ab')}</span><input type="date" bind:value={kk.valid_from} required /></label>
        <p><button class="btn">{t('lohn.kk.anlegen')}</button></p>
      </form>
    </details>
  </section>
  <NichtUnterstuetzt />
{/if}

{#if id === 'neu'}
  <Sheet title={t('lohn.p.neu')} sub={t('lohn.p.neu.zeile')} close={ZU} trail={[[t('nav.lohn'), '#' + ZU]]}>
    <form id="lohn-neu" class="stack" onsubmit={anlegen}>
      <fieldset>
        <legend class="label">{t('lohn.p.wie')}</legend>
        {#each ['angestellte', 'geschaeftsfuehrer', 'minijob'] as const as a (a)}
          <label class="check"><input type="radio" name="art" value={a} bind:group={f.art} /> <span>{t(`lohn.art.${a}`)}</span></label>
        {/each}
      </fieldset>
      {#if f.art === 'geschaeftsfuehrer'}
        <fieldset class="note attn">
          <legend class="label">{t('lohn.gf.titel')}</legend>
          <p class="small">{t('lohn.gf.zeile')}</p>
          <p>{t('lohn.gf.beschaeftigter')}</p>
          <label class="check"><input type="radio" name="besch" value="nein" bind:group={f.beschaeftigter} required /> <span>{t('lohn.gf.nein')}</span></label>
          <label class="check"><input type="radio" name="besch" value="ja" bind:group={f.beschaeftigter} required /> <span>{t('lohn.gf.ja')}</span></label>
          {#if f.beschaeftigter === 'nein'}
            <label class="field"><span>{t('lohn.gf.uv')}</span><select bind:value={f.uv} data-testid="gf-uv"><option value="">{t('lohn.gf.uv.offen')}</option><option value="ja">{t('lohn.gf.uv.ja')}</option><option value="nein">{t('lohn.gf.uv.nein')}</option></select></label>
          {/if}
          <p>{t('lohn.gf.herkunft')}</p>
          <label class="check"><input type="radio" name="herkunft" value="eigene_angabe" bind:group={f.herkunft} required /> <span>{t('lohn.gf.eigene_angabe')}</span></label>
          <label class="check"><input type="radio" name="herkunft" value="bescheid" bind:group={f.herkunft} required /> <span>{t('lohn.gf.bescheid')}</span></label>
          {#if f.herkunft === 'bescheid'}
            <label class="field"><span>{t('lohn.gf.bescheid.datum')}</span><input type="date" bind:value={f.bescheidDatum} required /></label>
            <label class="field"><span>{t('lohn.gf.bescheid.datei')}</span><input type="file" accept="application/pdf,image/*" bind:files={bescheidDatei} /></label>
            <p class="small quiet">{t('lohn.gf.bescheid.zeile')}</p>
          {/if}
        </fieldset>
      {/if}
      <fieldset>
        <legend class="label">{t('lohn.g.person')}</legend>
        <label class="field"><span>{t('lohn.p.name')}</span><input bind:value={f.name} required autocomplete="off" /></label>
        <label class="field"><span>{t('lohn.p.beginn')}</span><input type="date" bind:value={f.beginn} required /></label>
        <label class="field"><span>{t('lohn.p.arbeitslohn.monat')}</span><input bind:value={f.arbeitslohn} required inputmode="decimal" placeholder={eingabe(300000)} autocomplete="off" /></label>
        <label class="field"><span>{t('lohn.p.iban')}</span><input class="mono" bind:value={f.iban} autocomplete="off" /></label>
        <label class="field"><span>{t('lohn.p.anschrift')}</span><input bind:value={f.anschrift} autocomplete="off" /></label>
        <label class="field"><span>{t('lohn.p.geburtsdatum')}</span><input type="date" bind:value={f.geburtsdatum} /></label>
        <label class="field"><span>{t('lohn.p.vnr')}</span><input class="mono" bind:value={f.vnr} autocomplete="off" /></label>
        {#if f.art !== 'minijob'}<label class="field"><span>{t('lohn.p.idnr')}</span><input class="mono" bind:value={f.idnr} inputmode="numeric" autocomplete="off" /></label>{/if}
      </fieldset>
      {#if f.art !== 'minijob'}
        <fieldset>
          <legend class="label">{t('lohn.g.elstam')}</legend>
          <p class="small quiet">{t('lohn.elstam.zeile')}</p>
          <label class="field"><span>{t('lohn.p.klasse')}</span><select bind:value={f.steuerklasse}>{#each ['1', '2', '3', '4', '5', '6'] as k (k)}<option value={k}>{k}</option>{/each}</select></label>
          <label class="field"><span>{t('lohn.p.zkf')}</span><input bind:value={f.kinderfreibetraege} inputmode="decimal" autocomplete="off" /></label>
          <label class="field"><span>{t('lohn.p.konfession')}</span><select bind:value={f.konfession}><option value="">{t('lohn.konf.keine')}</option><option value="ev">{t('lohn.konf.ev')}</option><option value="rk">{t('lohn.konf.rk')}</option></select></label>
          {#if f.konfession}<label class="check"><input type="checkbox" bind:checked={f.kappung} /> <span use:tip={t('lohn.p.kappung.tip')}>{t('lohn.p.kappung')}</span></label>{/if}
          <label class="field"><span>{t('lohn.p.elstam_am')}</span><input type="date" bind:value={f.elstam} required /></label>
        </fieldset>
      {:else}
        <input type="hidden" bind:value={f.elstam} />
      {/if}
      <fieldset>
        <legend class="label">{t('lohn.g.sv')}</legend>
        {#if f.art === 'minijob'}
          <label class="check"><input type="checkbox" bind:checked={f.befreit} /> <span>{t('lohn.p.befreit')}</span></label>
        {:else}
          <label class="field"><span>{t('lohn.p.kv')}</span><select bind:value={f.kv}>{#each ['pflicht', 'privat', 'freiwillig_firmenzahler', 'freiwillig_selbstzahler', 'keine'] as const as k (k)}<option value={k}>{t(`lohn.kv.${k}`)}</option>{/each}</select></label>
          {#if f.kv === 'pflicht'}
            <label class="field"><span>{t('lohn.p.kasse')}</span><select bind:value={f.kasse} required><option value="" disabled>{t('lohn.p.kasse.waehlen')}</option>{#each kassen as k (k.krankenkasse_id)}<option value={k.krankenkasse_id}>{k.name}</option>{/each}</select></label>
            {#if !kassen.length}<p class="small attn-text">{t('lohn.p.kasse.fehlt')}</p>{/if}
          {/if}
          {#if f.kv === 'privat'}<label class="field"><span>{t('lohn.p.basis')}</span><input bind:value={f.basis} inputmode="decimal" autocomplete="off" /></label>{/if}
          <label class="check"><input type="checkbox" bind:checked={f.rv} /> <span>{t('lohn.p.rv')}</span></label>
          <label class="check"><input type="checkbox" bind:checked={f.av} /> <span>{t('lohn.p.av')}</span></label>
          <label class="check"><input type="checkbox" bind:checked={f.kinderlos} /> <span>{t('lohn.p.kinderlos')}</span></label>
          <label class="field"><span>{t('lohn.p.kinder')}</span><input type="number" min="0" max="9" bind:value={f.kinder} /></label>
        {/if}
      </fieldset>
      <Refusal error={fehler} />
    </form>
    {#snippet foot()}<button class="btn primary" form="lohn-neu" disabled={busy}>{t('lohn.p.speichern')}</button>{/snippet}
  </Sheet>
{:else if person}
  {@const s = aktuell(person)}
  {@const keys = person.staende.at(-1)?.keys}
  <Sheet title={person.name} sub={t('lohn.p.nr', { nr: person.personalnummer })} close={ZU} trail={[[t('nav.lohn'), '#' + ZU]]}>
    <section>
      <h3 class="label">{t('lohn.g.beschaeftigung')}</h3>
      <dl class="kv">
        <div><dt>{t('lohn.p.art')}</dt><dd>{t(`lohn.art.${s.kind}` as Key)}</dd></div>
        <div><dt>{t('lohn.p.beginn')}</dt><dd>{datum(s.start)}</dd></div>
        {#if s.end}<div><dt>{t('lohn.p.ende')}</dt><dd data-testid="austritt">{datum(s.end)}</dd></div>{/if}
        <div><dt>{t('lohn.p.arbeitslohn.monat')}</dt><dd>{geld(s.arbeitslohn)}</dd></div>
        {#if person.iban}<div><dt>{t('lohn.p.iban')}</dt><dd class="mono">{person.iban}</dd></div>{/if}
        {#if s.status_origin}<div><dt>{t('lohn.gf.herkunft')}</dt><dd>{t(`lohn.gf.${s.status_origin}` as Key)}</dd></div>{/if}
        {#if s.statusfeststellung}<div><dt>{t('lohn.gf.sf')}</dt><dd data-testid="bescheid">{t('lohn.gf.bescheid.wert', { datum: datum(s.statusfeststellung.date), ergebnis: t(s.statusfeststellung.beschaeftigter ? 'lohn.gf.ja' : 'lohn.gf.nein') })}{#if s.statusfeststellung.beleg_id}{' · '}{t('lohn.gf.bescheid.beleg')}{/if}</dd></div>{/if}
        {#if s.postal_address}<div><dt>{t('lohn.p.anschrift')}</dt><dd>{s.postal_address}</dd></div>{/if}
        {#if s.date_of_birth}<div><dt>{t('lohn.p.geburtsdatum')}</dt><dd>{datum(s.date_of_birth)}</dd></div>{/if}
        {#if s.versicherungsnummer}<div><dt>{t('lohn.p.vnr')}</dt><dd class="mono">{s.versicherungsnummer}</dd></div>{/if}
        {#if s.identifikationsnummer}<div><dt>{t('lohn.p.idnr')}</dt><dd class="mono">{s.identifikationsnummer}</dd></div>{/if}
      </dl>
    </section>
    {#if s.kind !== 'minijob'}
      <section>
        <h3 class="label">{t('lohn.g.elstam')}</h3>
        <dl class="kv">
          <div><dt>{t('lohn.p.klasse')}</dt><dd>{s.lohnsteuer.steuerklasse}</dd></div>
          <div><dt>{t('lohn.p.zkf')}</dt><dd>{shownNumber(s.lohnsteuer.kinderfreibetraege ?? '0')}</dd></div>
          {#if Number(s.lohnsteuer.freibetrag_jahr)}<div><dt>{t('lohn.el.fb.jahr')}</dt><dd data-testid="freibetrag">{geld(s.lohnsteuer.freibetrag_jahr)}</dd></div>{/if}
          <div><dt>{t('lohn.p.konfession')}</dt><dd>{t(s.lohnsteuer.konfession ? (`lohn.konf.${s.lohnsteuer.konfession}` as Key) : 'lohn.konf.keine')}</dd></div>
          {#if s.lohnsteuer.kirchensteuer_kappung}<div><dt>{t('lohn.p.kappung.kurz')}</dt><dd data-testid="kappung">{t('lohn.p.kappung.ja')}</dd></div>{/if}
          <div><dt>{t('lohn.p.elstam_am')}</dt><dd>{datum(s.elstam_abgerufen_am)}</dd></div>
        </dl>
        <Elstam id={person.employee_id} lohnsteuer={s.lohnsteuer} geaendert={laden} />
      </section>
    {/if}
    <section>
      <h3 class="label">{t('lohn.g.sv')}</h3>
      <dl class="kv">
        {#if s.kind === 'minijob'}
          <div><dt>{t('lohn.p.kasse')}</dt><dd>{t('lohn.minijobzentrale')}</dd></div>
          <div><dt>{t('lohn.p.befreit')}</dt><dd>{t(s.von_rv_befreit ? 'lohn.ja' : 'lohn.nein')}</dd></div>
        {:else}
          <div><dt>{t('lohn.p.kv')}</dt><dd>{t(`lohn.kv.${s.sv.krankenversicherung}` as Key)}</dd></div>
          {#if s.krankenkasse_id}<div><dt>{t('lohn.p.kasse')}</dt><dd>{kasse(s.krankenkasse_id)}</dd></div>{/if}
          <div><dt>{t('lohn.p.rv')}</dt><dd>{t(s.sv.rentenversicherung ? 'lohn.ja' : 'lohn.nein')}</dd></div>
          <div><dt>{t('lohn.p.av')}</dt><dd>{t(s.sv.arbeitslosenversicherung ? 'lohn.ja' : 'lohn.nein')}</dd></div>
          <div><dt>{t('lohn.p.kinderlos')}</dt><dd>{t(s.sv.kinderlos_ueber_23 ? 'lohn.ja' : 'lohn.nein')}</dd></div>
        {/if}
        {#if keys}
          <div><dt>{t('lohn.p.bgr')}</dt><dd class="mono" data-testid="bgr">{keys.beitragsgruppe}</dd></div>
          <div><dt>{t('lohn.p.pgr')}</dt><dd data-testid="pgr">{keys.person_group_proposal ? t('lohn.p.pgr.vorschlag', { pgr: keys.person_group }) : keys.person_group}</dd></div>
        {/if}
      </dl>
      <p class="small quiet">{t(keys ? 'lohn.p.schluessel.zeile' : 'lohn.p.schluessel.keine')}</p>
    </section>
    {#if person.staende.length > 1}
      <section>
        <h3 class="label">{t('lohn.p.staende')}</h3>
        <ul class="plain small">{#each person.staende as st (st.valid_from + JSON.stringify(st.stand))}<li>{t('lohn.p.stand_ab', { datum: datum(st.valid_from) })}{#if st.stand.end}{' · '}{t('lohn.p.bis', { datum: datum(st.stand.end) })}{/if}</li>{/each}</ul>
      </section>
    {/if}
    {#if !s.end}
      <section>
        <h3 class="label">{t('lohn.p.austritt')}</h3>
        <form class="austritt" onsubmit={austreten}>
          <label class="field"><span>{t('lohn.p.austritt.monat')}</span><input type="month" bind:value={austritt} required /></label>
          <button class="btn" disabled={busy}>{t('lohn.p.austritt.knopf')}</button>
        </form>
        <p class="small quiet">{t('lohn.p.austritt.zeile')}</p>
      </section>
    {/if}
    <Refusal error={fehler} />
    {#snippet foot()}<a class="btn" href={`#/lohn/abrechnungen/konto-${person.employee_id}`}>{t('lohn.konto')}</a>{/snippet}
  </Sheet>
{/if}

<style>
  .block {
    margin-top: var(--s6);
  }
  .kk {
    grid-template-columns: minmax(0, 1fr) auto;
  }
  .raster,
  .austritt {
    display: flex;
    flex-wrap: wrap;
    gap: var(--s3);
    align-items: flex-end;
    margin-top: var(--s3);
  }
  .raster .field {
    flex: 1 1 180px;
  }
  fieldset {
    border: 0;
    margin: 0 0 var(--s4);
    padding: 0;
    display: grid;
    gap: var(--s2);
  }
  fieldset.note {
    padding: var(--s3) var(--s4);
  }
  section {
    margin-bottom: var(--s4);
  }
  .label {
    font-size: var(--fs-sm);
    margin: 0 0 var(--s2);
  }
  .kv {
    display: grid;
    grid-template-columns: minmax(0, 1fr) minmax(0, 1fr);
    gap: var(--s2) var(--s4);
    margin: 0;
  }
  .kv dt {
    color: var(--ink-2);
    font-size: var(--fs-sm);
  }
  .kv dd {
    margin: 0;
  }
  @media (max-width: 760px) {
    .kv {
      grid-template-columns: minmax(0, 1fr);
    }
  }
  .plain {
    list-style: none;
    padding: 0;
    margin: 0;
  }
</style>
