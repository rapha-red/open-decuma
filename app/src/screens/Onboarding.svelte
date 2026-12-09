<script lang="ts">
  import Glosse from '../lib/Glosse.svelte'
  // Full-screen interview, one question per step. Earlier answers stand above with "Ändern".
  // Nothing is created before the last step, so leaving early leaves nothing behind.
  import { tick } from 'svelte'
  import { command, query, mandantHeader } from '../lib/api'
  import { app, laden, wechseln } from '../lib/app.svelte'
  import { t, datum } from '../lib/i18n.svelte'
  import { FORMEN, gewinnWarum, heute, type Rechtsform } from '../lib/mandant'
  import { typedNumber } from '../lib/buch'
  import { go } from '../lib/router.svelte'
  import { S, type Key } from '../lib/strings'
  import Refusal from '../lib/Refusal.svelte'
  import Icon from '../lib/Icon.svelte'
  import Kontext from '../lib/Kontext.svelte'

  type Art = 'firma' | 'selbst' | 'gesellschaft' | 'privat' | 'gruendung'
  type Nutzung = NonNullable<NonNullable<typeof app.account>['usage']>
  type Schritt = 'nutzung' | 'art' | 'form' | 'taetigkeit' | 'person' | 'name' | 'gewinn' | 'ust' | 'beginn' | 'vaz' | 'vorschlag' | 'finanzamt' | 'fertig'
  // A Gründung chooses GmbH or UG, like a company (D-154).
  // Profi part: the Kontenrahmen, fixed at creation (SKR04 unless chosen otherwise).
  let rahmen = $state('skr04')
  const a = $state({
    nutzung: (app.account?.usage ?? null) as Nutzung | null,
    art: (app.account?.usage === 'haushalt' ? 'privat' : null) as Art | null,
    form: null as Rechtsform | null,
    taetigkeit: null as 'gewerbebetrieb' | 'freiberuflich' | null,
    /** The activity in the person's words: what the sources say about it (#208); never an answer. */
    was: '',
    /** The Mandant's context in the person's words (optional); a Selbstständige's is the activity above. */
    kontext: '',
    vorname: app.account?.display_name?.split(' ')[0] ?? '',
    nachname: app.account?.display_name?.split(' ').slice(1).join(' ') ?? '',
    zweite: false,
    vorname2: '',
    nachname2: '',
    name: '',
    /** The Gewinnermittlung of a Selbstständige or a Personengesellschaft; a GmbH or UG has a Bilanz. */
    gewinn: null as 'einnahmenueberschuss' | 'bilanz' | null,
    ust: null as 'ja' | 'klein' | null,
    vaz: null as 'monat' | 'quartal' | 'befreit' | null,
    beginn: '',
    /** "Weiß ich noch nicht": the tax that decides, and the proposal taken (D-274). */
    unbekannt: false,
    steuer: '',
    /** Selbstständig: the Finanzamt of the home and of the place of management, and the one confirmed (#219). */
    faWohnsitz: '',
    faBetrieb: '',
    finanzamt: '',
  })
  let vorschlag = $state<{ voranmeldungszeitraum: 'monat' | 'quartal' | 'befreit'; reason: string } | null>(null)
  const jahr = Number(heute().slice(0, 4))
  const neu = $derived(!!a.beginn && Number(a.beginn.slice(0, 4)) === jahr)
  // The question comes once, before the first Mandant; the answer is an Account setting.
  const fragtNutzung = app.mandanten.length === 0 && !app.account?.usage
  // An Account that has a Mandant but no name of its person (one from before the name was asked, or
  // invited to a Mandant) is asked the name only, and no Mandant is created.
  const nurName = app.mandanten.length > 0 && !app.account?.display_name?.trim()
  // Until the onboarding is done there is no way out of it (onboardingOffen); a further Mandant can be left.
  const pflicht = app.mandanten.length === 0 || nurName
  let schritt = $state<Schritt>(nurName ? 'person' : fragtNutzung ? 'nutzung' : a.nutzung === 'haushalt' ? 'person' : 'art')
  let angelegt = $state(false)
  let error = $state<unknown>(null)
  let busy = $state(false)
  let heading = $state<HTMLElement>()

  /** The steps that apply to the answers so far. */
  const folge = $derived.by((): Schritt[] => {
    if (nurName) return ['person']
    const s: Schritt[] = fragtNutzung ? ['nutzung'] : []
    if (a.nutzung !== 'haushalt') s.push('art')
    if (a.art === 'selbst') s.push('taetigkeit')
    else if (a.art !== 'privat') s.push('form')
    s.push('person')
    if (a.art !== 'privat') s.push('name')
    if (a.art === 'selbst' || a.art === 'gesellschaft') s.push('gewinn')
    if (a.art !== 'privat') s.push('ust')
    if (a.art !== 'privat' && a.ust === 'klein') s.push('beginn')
    if (a.art !== 'privat' && a.ust !== 'klein') s.push('vaz')
    if (a.art !== 'privat' && a.ust !== 'klein' && a.unbekannt) s.push('vorschlag')
    if (a.art === 'selbst') s.push('finanzamt')
    return [...s, 'fertig']
  })
  const index = $derived(folge.indexOf(schritt))
  const vorher = $derived(folge.slice(0, index))

  async function zu(s: Schritt) {
    schritt = s
    error = null
    await tick()
    heading?.focus()
  }
  const weiter = () => zu(folge[index + 1])

  // Gewerbe or freier Beruf (#208): the sources on the named activity and the consequences of both
  // answers, refreshed while typing; nothing is preselected.
  const leitfaden = (activity: string, fa: { home_tax_office?: string; management_tax_office?: string } = {}) => query('betrieb.activity_guide', { activity, ...fa })
  let guide = $state<Awaited<ReturnType<typeof leitfaden>> | null>(null)
  let timer: ReturnType<typeof setTimeout> | undefined
  $effect(() => {
    if (schritt !== 'taetigkeit') return
    const was = a.was
    clearTimeout(timer)
    timer = setTimeout(() => leitfaden(was).then((g) => (guide = g), () => (guide = null)), 250)
  })
  const folgen = (k: string) => guide?.answers.find((x) => x.activity_kind === k)?.consequences ?? []
  // The Finanzamt (#219): the guide proposes the Wohnsitz- or the Betriebsfinanzamt by the answer;
  // the person confirms it or types another, nothing is taken without that.
  let faVorschlag = $state<{ tax_office: string; reason: string } | null>(null)
  async function finanzamtVorschlagen(e: SubmitEvent) {
    e.preventDefault()
    error = null
    try {
      const g = await leitfaden(a.was || a.name, { home_tax_office: a.faWohnsitz.trim() || undefined, management_tax_office: a.faBetrieb.trim() || undefined })
      faVorschlag = g.answers.find((x) => x.activity_kind === a.taetigkeit)?.tax_office_proposal ?? null
    } catch (err) {
      error = err
    }
  }
  /** An answer to the first question: stored as the Account setting, and "haushalt" settles the art. */
  async function nutzen(k: Nutzung) {
    error = null
    try {
      const info = await command('account.set_usage', { usage: k })
      if (app.account) app.account.usage = info.usage
      a.nutzung = k
      a.art = k === 'haushalt' ? 'privat' : null
      await weiter()
    } catch (err) {
      error = err
    }
  }
  /** "Ändern" reopens a step and drops the answers after it. */
  function aendern(s: Schritt) {
    const i = folge.indexOf(s)
    if (i < folge.indexOf('ust')) a.ust = null
    if (i < folge.indexOf('vaz') || s === 'ust' || s === 'vaz') ((a.vaz = null), (a.unbekannt = false), (vorschlag = null))
    zu(s)
  }

  const antwort = (s: Schritt): string => {
    if (s === 'nutzung') return t(`ob.nutzung.${a.nutzung}` as Key)
    if (s === 'art') return t(`ob.art.${a.art}` as Key)
    if (s === 'form') return t(`rf.${a.form}` as Key)
    if (s === 'taetigkeit') return t(`ta.${a.taetigkeit}` as Key)
    if (s === 'person') return [`${a.vorname} ${a.nachname}`, a.zweite ? `${a.vorname2} ${a.nachname2}` : ''].filter(Boolean).join(', ')
    if (s === 'name') return a.name
    if (s === 'gewinn') return t(`wert.gewinn.${a.gewinn}` as Key)
    if (s === 'ust') return t(a.ust === 'klein' ? 'antwort.ust.klein' : 'antwort.ust.ja')
    if (s === 'beginn') return datum(a.beginn)
    if (s === 'vaz') return t(a.unbekannt ? 'wert.vaz.unbekannt' : (`wert.vaz.${a.vaz}` as Key))
    if (s === 'vorschlag') return t(`wert.vaz.${a.vaz}` as Key)
    if (s === 'finanzamt') return a.finanzamt || t('wert.offen')
    return ''
  }

  // The AV-Vertrag the installation asks of a business, unless this version is accepted already (R1-04).
  const avv = $derived.by(() => {
    const x = (app.links.rechtstexte ?? []).find((r) => r.kind === 'avv')
    return x && a.art !== 'privat' && !app.account?.rechtstexte.some((r) => r.kind === 'avv' && r.version === x.version) ? x : null
  })
  let avvOk = $state(false)

  async function anlegen() {
    busy = true
    error = null
    try {
      const natuerlich = a.art === 'selbst' || a.art === 'privat'
      const personen = natuerlich ? [{ first_name: a.vorname.trim(), last_name: a.nachname.trim() }] : []
      if (a.art === 'privat' && a.zweite) personen.push({ first_name: a.vorname2.trim(), last_name: a.nachname2.trim() })
      const anzeigename = a.art === 'privat' ? personen.map((p) => `${p.first_name} ${p.last_name}`).join(' und ') : a.name.trim()
      // A business accepts the AV-Vertrag first: the server waits for it on the Mandant's Commands.
      if (avv) await command('account.accept_legal_texts', { texts: [{ kind: 'avv', version: avv.version }] })
      const r = await command(
        'mandant.create',
        { display_name: anzeigename, mandantenart: a.art === 'gesellschaft' ? 'personengesellschaft' : natuerlich ? 'natuerliche_person' : 'juristische_person', rechtsform: natuerlich ? undefined : a.form!, persons: personen, kontenrahmen: a.art === 'selbst' ? undefined : rahmen, haushalt: natuerlich ? a.art === 'privat' : undefined },
        { idempotencyKey: key },
      )
      mandantHeader.id = r.mandant_id
      if (a.art === 'selbst') await command('betrieb.create', { name: a.name.trim(), person_id: r.persons[0], kontenrahmen: rahmen, taetigkeitsart: a.taetigkeit! })
      if (a.finanzamt) await command('master_data.set', { finanzamt: a.finanzamt })
      const kontext = (a.art === 'selbst' ? a.was : a.kontext).trim()
      if (kontext) await command('master_data.set', { context: kontext })
      if (a.gewinn) await command('master_data.set_from', { valid_from: heute(), gewinnermittlung: a.gewinn })
      // The Tätigkeitsbeginn first: the backend dates the first Kleinunternehmer status from it.
      if (a.beginn) await command('master_data.set_from', { valid_from: a.beginn, taetigkeit_beginn: true })
      // The stated period holds for the calendar year; the backend dates it (D-274).
      if (a.ust) await command('master_data.set_from', { valid_from: heute(), kleinunternehmer: a.ust === 'klein', voranmeldungszeitraum: a.vaz ?? undefined })
      if (a.unbekannt && !neu && a.steuer) await command('master_data.set_from', { valid_from: `${jahr}-01-01`, steuer_vorjahr: typedNumber(a.steuer) })
      if (a.vaz) await command('voranmeldungszeitraum.check', {})
      // after the Mandant exists a failure must not repeat the steps above; a missing name is asked
      // again on the next screen (onboardingOffen)
      await command('account.set_data', { display_name: `${a.vorname.trim()} ${a.nachname.trim()}` }).catch(() => {})
      await laden()
      wechseln(r.mandant_id)
      angelegt = true
      await tick()
      heading?.focus()
    } catch (err) {
      error = err
    } finally {
      busy = false
    }
  }
  const key = crypto.randomUUID()

  async function nameSpeichern() {
    busy = true
    error = null
    try {
      await command('account.set_data', { display_name: `${a.vorname.trim()} ${a.nachname.trim()}` })
      await laden()
      go('/startseite')
    } catch (err) {
      error = err
    } finally {
      busy = false
    }
  }

  async function vorschlagen(e: SubmitEvent) {
    e.preventDefault()
    error = null
    try {
      vorschlag = await query('voranmeldungszeitraum.proposal', { taetigkeit_beginn: a.beginn || undefined, steuer: a.steuer ? typedNumber(a.steuer) : a.steuer })
    } catch (err) {
      error = err
    }
  }

  // the Gewinnermittlung explains itself per Rechtsform (a natürliche Person has none)
  const hilfe = $derived((['erkennen', 'steht', 'warum'] as const).map((h) => [h, schritt === 'gewinn' && h === 'warum' ? gewinnWarum(a.art === 'selbst' ? null : a.form) : `ob.${schritt}.${h}`] as const).filter(([, k]) => k in S))
</script>

<header class="bare-top">
  <span class="wordmark"><img class="wm" src="/wordmark.svg" alt="Decuma" width="134" height="26" /></span>
  <span class="quiet">{t('ob.schritt', { n: index + 1, m: folge.length })}</span>
  {#if !pflicht}<a href="#/startseite">{t('ob.verlassen')}</a>{/if}
</header>

<main class="interview" id="main">
  <div class="interview-main">
    {#if vorher.length && !angelegt}
      <ol class="transcript" aria-label={t('ob.bisher')}>
        {#each vorher as s (s)}
          <li><span class="quiet">{t(`ob.${s}.frage` as Key)}</span> <strong>{antwort(s)}</strong> <button type="button" class="link-btn" onclick={() => aendern(s)}>{t('aktion.aendern')}<span class="sr"> {t(`ob.${s}.frage` as Key)}</span></button></li>
        {/each}
      </ol>
    {/if}

    {#if angelegt}
      <h1 tabindex="-1" bind:this={heading}>{t('ob.fertig.titel')}</h1>
      <p>{t('ob.fertig.text')}</p>
      <h2>{t('ob.beleg.titel')}</h2>
      <p>{t('ob.beleg.text')}</p>
      <p class="actions left"><a class="btn primary big" href="#/startseite/scannen">{t('ob.beleg.aktion')}</a><a class="btn big" href="#/startseite">{t('ob.in_die_app')}</a></p>
    {:else}
      <h1 tabindex="-1" bind:this={heading}>{t(`ob.${schritt}.frage` as Key)}</h1>
      {#if schritt === 'nutzung'}
        <div class="cards">
          {#each ['unternehmen', 'haushalt', 'mehrere'] as const as k (k)}
            <button type="button" class="card-btn" onclick={() => nutzen(k)}>
              <span><span class="card-title">{t(`ob.nutzung.${k}` as Key)}</span><span class="quiet">{t(`ob.nutzung.${k}.zeile` as Key)}</span></span>
              <Icon name="right" />
            </button>
          {/each}
        </div>
        <Refusal {error} />
      {:else if schritt === 'art'}
        <div class="cards">
          {#each (['firma', 'selbst', 'gesellschaft', 'privat', 'gruendung'] as Art[]).filter((k) => !(k === 'privat' && a.nutzung === 'unternehmen')) as k (k)}
            <button type="button" class="card-btn" onclick={() => ((a.art = k), weiter())}>
              <span><span class="card-title">{t(`ob.art.${k}` as Key)}</span><span class="quiet">{t(`ob.art.${k}.zeile` as Key)}</span></span>
              <Icon name="right" />
            </button>
          {/each}
        </div>
      {:else if schritt === 'form'}
        <div class="cards">
          {#each FORMEN[a.art === 'gesellschaft' ? 'gesellschaft' : 'firma'] as k (k)}
            <button type="button" class="card-btn" onclick={() => ((a.form = k), weiter())}>
              <span class="card-title">{t(`rf.${k}` as Key)}</span>
              <Icon name="right" />
            </button>
          {/each}
        </div>
      {:else if schritt === 'taetigkeit'}
        <div class="field">
          <label for="ob-was">{t('ob.taetigkeit.was')}</label>
          <input id="ob-was" bind:value={a.was} autocomplete="off" aria-describedby="ob-was-tip" />
          <p id="ob-was-tip" class="quiet small">{t('ob.taetigkeit.was.tip')}</p>
        </div>
        {#if a.was.trim() && guide && (guide.hints.length || guide.notice)}
          <section class="ob-quellen" aria-live="polite" data-testid="taetigkeit-hinweise">
            <h2 class="small">{t('ob.taetigkeit.quellen')}</h2>
            {#each guide.hints as h (h.reference + h.statement)}
              <p>{#if h.statement}{h.statement}{' '}{/if}<a href={h.url} target="_blank" rel="noopener noreferrer">{h.reference}<span aria-hidden="true">&nbsp;↗</span></a></p>
            {/each}
            {#if guide.notice}<p>{guide.notice}</p>{/if}
          </section>
        {/if}
        <div class="cards">
          {#each ['gewerbebetrieb', 'freiberuflich'] as const as k (k)}
            <button type="button" class="card-btn" onclick={() => ((a.taetigkeit = k), weiter())}>
              <span>
                <span class="card-title">{t(`ta.${k}`)}</span>
                {#each folgen(k) as f (f.key)}<span class="quiet small ob-folge">{f.text}</span>{/each}
              </span>
              <Icon name="right" />
            </button>
          {/each}
        </div>
      {:else if schritt === 'person'}
        <form onsubmit={(e) => (e.preventDefault(), nurName ? nameSpeichern() : weiter())}>
          <div class="field"><label for="ob-vor">{t('feld.vorname')}</label><input id="ob-vor" bind:value={a.vorname} required autocomplete="given-name" /></div>
          <div class="field"><label for="ob-nach">{t('feld.nachname')}</label><input id="ob-nach" bind:value={a.nachname} required autocomplete="family-name" /></div>
          {#if a.art === 'privat' && !nurName}
            <label class="check"><input type="checkbox" bind:checked={a.zweite} /><span>{t('ob.zweite')}</span></label>
            {#if a.zweite}
              <div class="field"><label for="ob-vor2">{t('feld.vorname_zweite')}</label><input id="ob-vor2" bind:value={a.vorname2} required autocomplete="off" /></div>
              <div class="field"><label for="ob-nach2">{t('feld.nachname_zweite')}</label><input id="ob-nach2" bind:value={a.nachname2} required autocomplete="off" /></div>
            {/if}
            <Kontext bind:value={a.kontext} privat optional id="ob-kontext" />
          {/if}
          <Refusal {error} />
          <button class="btn primary" disabled={busy}>{t('aktion.weiter')}</button>
        </form>
      {:else if schritt === 'name'}
        <form onsubmit={(e) => (e.preventDefault(), weiter())}>
          <div class="field"><label for="ob-name">{t(a.art === 'selbst' ? 'feld.betrieb' : 'feld.firmenname')}</label><input id="ob-name" bind:value={a.name} required autocomplete="organization" /></div>
          {#if a.art !== 'selbst'}<Kontext bind:value={a.kontext} optional id="ob-kontext" />{/if}
          <button class="btn primary">{t('aktion.weiter')}</button>
        </form>
      {:else if schritt === 'gewinn'}
        <div class="cards">
          {#each ['einnahmenueberschuss', 'bilanz'] as const as k (k)}
            <button type="button" class="card-btn" onclick={() => ((a.gewinn = k), weiter())}>
              <span><span class="card-title">{t(`wert.gewinn.${k}`)}{#if k === 'einnahmenueberschuss' && a.art === 'selbst'}<span class="quiet small">{` ·\u00a0${t('ob.gewinn.vorschlag')}`}</span>{/if}</span><span class="quiet">{t(`wert.gewinn.${k}.zeile`)}</span></span>
              <Icon name="right" />
            </button>
          {/each}
        </div>
      {:else if schritt === 'ust'}
        <div class="cards">
          {#each [['ja', 'antwort.ust.ja', null], ['klein', 'antwort.ust.klein', 'folge.kleinunternehmer']] as const as [k, label, zeile] (k)}
            <button type="button" class="card-btn" onclick={() => ((a.ust = k), weiter())}>
              <span><span class="card-title">{t(label)}</span>{#if zeile}<span class="quiet">{t(zeile)}</span>{/if}</span>
              <Icon name="right" />
            </button>
          {/each}
        </div>
      {:else if schritt === 'beginn'}
        <form onsubmit={(e) => (e.preventDefault(), weiter())}>
          <div class="field"><label for="ob-beginn">{t('feld.taetigkeit_beginn')}</label><input id="ob-beginn" type="date" bind:value={a.beginn} required /></div>
          <button class="btn primary">{t('aktion.weiter')}</button>
        </form>
      {:else if schritt === 'vaz'}
        <div class="cards">
          {#each ['quartal', 'monat', 'befreit', 'unbekannt'] as const as k (k)}
            <button type="button" class="card-btn" onclick={() => (k === 'unbekannt' ? ((a.unbekannt = true), (a.vaz = null)) : ((a.unbekannt = false), (a.vaz = k)), queueMicrotask(weiter))}>
              <span><span class="card-title">{t(`wert.vaz.${k}`)}</span><span class="quiet">{t(`folge.vaz.${k}`)}</span></span>
              <Icon name="right" />
            </button>
          {/each}
        </div>
      {:else if schritt === 'vorschlag'}
        <form onsubmit={vorschlagen}>
          <div class="field"><label for="ob-vbeginn">{t('feld.taetigkeit_beginn')}</label><input id="ob-vbeginn" type="date" bind:value={a.beginn} required /></div>
          <div class="field"><label for="ob-steuer">{t(neu ? 'ob.vorschlag.steuer.neu' : 'ob.vorschlag.steuer.vorjahr', { jahr: neu ? jahr : jahr - 1 })}</label><input id="ob-steuer" inputmode="decimal" bind:value={a.steuer} required /></div>
          <Refusal {error} />
          <button class="btn">{t('ob.vorschlag.aktion')}</button>
        </form>
        {#if vorschlag}
          <p role="status"><strong>{t('ob.vorschlag.ergebnis', { wert: t(`wert.vaz.${vorschlag.voranmeldungszeitraum}` as Key) })}</strong></p>
          <p>{vorschlag.reason}</p>
          <button type="button" class="btn primary" onclick={() => ((a.vaz = vorschlag!.voranmeldungszeitraum), weiter())}>{t('ob.vorschlag.uebernehmen')}</button>
        {/if}
      {:else if schritt === 'finanzamt'}
        <form onsubmit={finanzamtVorschlagen}>
          <div class="field"><label for="ob-fa-wohnsitz">{t('ob.finanzamt.wohnsitz')}</label><input id="ob-fa-wohnsitz" bind:value={a.faWohnsitz} required={a.taetigkeit === 'freiberuflich'} autocomplete="off" /></div>
          {#if a.taetigkeit === 'gewerbebetrieb'}
            <div class="field"><label for="ob-fa-betrieb">{t('ob.finanzamt.betrieb')}</label><input id="ob-fa-betrieb" bind:value={a.faBetrieb} required autocomplete="off" /></div>
          {/if}
          <Refusal {error} />
          <button class="btn">{t('ob.finanzamt.aktion')}</button>
        </form>
        {#if faVorschlag}
          <p role="status" data-testid="fa-vorschlag"><strong>{t('ob.finanzamt.ergebnis', { fa: faVorschlag.tax_office })}</strong></p>
          <p class="quiet small">{faVorschlag.reason}</p>
          <button type="button" class="btn primary" onclick={() => ((a.finanzamt = faVorschlag!.tax_office), weiter())}>{t('ob.finanzamt.uebernehmen')}</button>
        {/if}
        <p><button type="button" class="link-btn" onclick={() => ((a.finanzamt = ''), weiter())}>{t('ob.finanzamt.spaeter')}</button></p>
      {:else if schritt === 'fertig'}
        <p>{t('ob.abschluss.text')}</p>
        {#if app.profi && a.art !== 'privat'}
          <label class="field"><span><Glosse text={t('feld.kontenrahmen')} imLink /></span><select bind:value={rahmen}><option value="skr04">SKR04</option><option value="skr03">SKR03</option></select></label>
          <p class="quiet small">{t('feld.kontenrahmen.fest')}</p>
        {/if}
        {#if avv}
          <label class="check"><input type="checkbox" bind:checked={avvOk} required /> <span>{t('rt.avv.check.1')}<a href={avv.link} target="_blank" rel="noopener">{t('rt.avv.check.link')}</a>{t('rt.avv.check.2')}</span></label>
        {/if}
        <Refusal {error} />
        <button type="button" class="btn primary big" disabled={busy || (!!avv && !avvOk)} onclick={anlegen}>{t('mandant.create')}</button>
      {/if}
      {#if index > 0}<p><button type="button" class="btn" onclick={() => zu(folge[index - 1])}>{t('aktion.zurueck')}</button></p>{/if}
    {/if}
  </div>
  {#if hilfe.length && !angelegt}
    <aside class="interview-help" aria-label={t('ob.hilfe')}>
      {#each hilfe as [h, k] (h)}
        <h2>{t(`ob.hilfe.${h}` as Key)}</h2>
        <p>{t(k as Key)}</p>
      {/each}
    </aside>
  {/if}
</main>

<style>
  .ob-quellen {
    margin: 0 0 var(--s3);
    padding: var(--s2) var(--s3);
    border-left: var(--hairline);
  }
  .ob-quellen p {
    margin: var(--s1) 0;
    overflow-wrap: anywhere;
  }
  .ob-folge {
    display: block;
  }
</style>
