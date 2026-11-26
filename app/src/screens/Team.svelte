<script lang="ts">
  import Glosse from '../lib/Glosse.svelte'
  // Konto > Team: one table of the people with a Zugriff and the pending invitations, the control to
  // restrict or revoke in the row; a row opens the detail sheet with the switches and what the person
  // did; "Zugriff erteilen" is a sheet. Who may give a Freigabe stays with the Inhaber.
  import { command, query, type Schemas, type Warnung } from '../lib/api'
  import { app, inhaber, waehlen } from '../lib/app.svelte'
  import { t, datum } from '../lib/i18n.svelte'
  import { seg, go } from '../lib/router.svelte'
  import type { Key } from '../lib/strings'
  import { tip } from '../lib/tip'
  import { toast } from '../lib/toast.svelte'
  import Sheet from '../lib/Sheet.svelte'
  import Table, { type Col } from '../lib/Table.svelte'
  import Confirm from '../lib/Confirm.svelte'
  import Refusal from '../lib/Refusal.svelte'
  import Warnungen from '../lib/Warnungen.svelte'
  import Rechte from '../lib/Rechte.svelte'

  type Z = Schemas['Teamzeile']
  type R = Schemas['Rechte']
  const basis = '#/konto/team'
  const trail: [string, string][] = [[t('konto.titel'), '#/konto'], [t('konto.tab.team'), basis]]
  const s = $derived(seg())
  const ich = (z: Z) => z.email.trim().toLowerCase() === app.account?.email.trim().toLowerCase()
  /** The Inhaber's row and a member's own row stay with the Inhaber. */
  const person_ = (z: Z) => z.art === 'teammitglied' || z.art === 'berater'
  const darf = (z: Z) => person_(z) && z.zustand === 'erteilt' && !ich(z)
  const BERUFE = ['steuerberater', 'wirtschaftspruefer', 'rechtsanwalt', 'buchhalter'] as const
  const artText = (z: Z) =>
    t(`team.art.${z.art}` as Key) + (z.art === 'einladung' && z.beruf ? ` · ${t('team.art.berater')}` : '') + (z.beruf ? `, ${t(`beruf.${z.beruf}` as Key)}` : '')

  const cols: Col<Z>[] = [
    { key: 'name', label: t('team.person'), sort: true, value: (z) => z.name || z.email },
    { key: 'art', label: t('team.art'), tip: t('team.art.tip'), options: ['inhaber', 'teammitglied', 'berater', 'einladung'].map((a) => [a, t(`team.art.${a}` as Key)]), value: artText },
    { key: 'rechte', label: t('team.rechte'), tip: t('team.rechte.tip'), value: (z) => (z.art === 'einladung' ? t(z.zustand === 'abgelaufen' ? 'team.einladung.abgelaufen' : 'team.einladung.offen') : z.zustand === 'widerrufen' ? t('team.widerrufen') : z.rechte_text.charAt(0).toUpperCase() + z.rechte_text.slice(1)) },
    { key: 'zuletzt_aktiv', label: t('team.aktiv'), sort: true, value: (z) => (z.art === 'einladung' ? t('team.bis', { datum: datum(z.laeuft_ab_am) }) : z.zuletzt_aktiv ? datum(z.zuletzt_aktiv, true) : t('team.nie')) },
  ]

  let reload = $state(0)
  let error = $state<unknown>(null)
  const neu = () => reload++

  async function tun(fn: () => Promise<unknown>) {
    error = null
    try {
      await fn()
    } catch (e) {
      error = e
    }
    neu()
  }

  // "Nur lesen" in one step, with the undo that restores the switches.
  const nurLesen = (z: Z, an: boolean) =>
    tun(async () => {
      await command('zugriff.nur_lesen', { zugriff_id: z.id, nur_lesen: an })
      if (an) toast(t('team.nur_lesen.ok', { name: z.name || z.email }), () => nurLesen(z, false))
      else toast(t('toast.gespeichert'))
    })

  let entziehen = $state<{ id: string; name: string } | null>(null)
  let frage = $state(false)

  /** The invitation link, shown once: after "Zugriff erteilen" without e-mail, or after "Link kopieren". */
  let link = $state<{ wer: string; link: string } | null>(null)
  async function kopieren(text: string) {
    try {
      await navigator.clipboard.writeText(text)
      toast(t('team.link.kopiert'))
    } catch {
      /* the field stays selectable */
    }
  }
  const linkHolen = (z: Z) =>
    tun(async () => {
      const r = await command('einladung.link', { einladung_id: z.id })
      link = { wer: z.email, link: r.link }
      kopieren(r.link)
    })
  const erneut = (z: Z) =>
    tun(async () => {
      const r = await command('einladung.erneut_senden', { einladung_id: z.id })
      if (r.per_mail) toast(t('team.gesendet', { wer: z.email }))
      else link = { wer: z.email, link: r.link }
    })
  const zurueck = (z: Z) =>
    tun(async () => {
      await command('einladung.zurueckziehen', { einladung_id: z.id })
      toast(t('team.zurueckgezogen', { wer: z.email }))
    })

  // Zugriff erteilen
  const start = (): Required<R> => ({ verwalten: true, freigabe: false, lohn: false })
  let email = $state('')
  let art = $state<'teammitglied' | 'berater'>('teammitglied')
  // no default: the person states the profession (D-282), none is preselected
  let beruf = $state<(typeof BERUFE)[number] | ''>('')
  let neuR = $state(start())
  let fehler = $state<unknown>(null)
  let busy = $state(false)
  let erteilt = $state<{ wer: string; link: string } | null>(null)
  $effect(() => {
    if (s[2] !== 'neu') {
      email = ''
      art = 'teammitglied'
      neuR = start()
      fehler = null
      erteilt = null
    }
  })
  async function einladen(e: SubmitEvent) {
    e.preventDefault()
    busy = true
    fehler = null
    try {
      const berater = art === 'berater'
      const r = await command('zugriff.einladen', { email: email.trim(), rechte: { ...neuR, freigabe: !berater && neuR.freigabe }, art, beruf: berater && beruf ? beruf : undefined })
      neu()
      if (r.per_mail) {
        toast(t('team.gesendet', { wer: email.trim() }))
        go(basis)
      } else erteilt = { wer: email.trim(), link: r.link }
    } catch (err) {
      fehler = err
    } finally {
      busy = false
    }
  }

  // Inhaberschaft übertragen: only to a team member with an accepted, active Zugriff; the second
  // factor is asked by the step-up of the app (critical action).
  let kandidaten = $state<Z[]>([])
  let an = $state('')
  let ihFehler = $state<unknown>(null)
  $effect(() => {
    if (s[2] !== 'inhaber') return
    an = ''
    ihFehler = null
    query('team.liste', {}).then((l) => (kandidaten = l.zeilen.filter((z) => z.art === 'teammitglied' && z.zustand === 'erteilt' && !z.nur_lesen)), (e) => (ihFehler = e))
  })
  const anName = $derived(kandidaten.find((z) => z.id === an))
  async function uebertragen() {
    busy = true
    ihFehler = null
    try {
      await command('inhaberschaft.uebertragen', { zugriff_id: an })
      toast(t('ih.done', { name: anName!.name || anName!.email }))
      waehlen(app.mandant)
      neu()
      go(basis)
    } catch (e) {
      ihFehler = e
    } finally {
      busy = false
    }
  }

  // detail
  let person = $state<Schemas['ZugriffDetail'] | null>(null)
  let warnungen = $state<Warnung[]>([])
  let detailFehler = $state<unknown>(null)
  $effect(() => {
    const id = s[2]
    person = null
    warnungen = []
    detailFehler = null
    if (id && id !== 'neu' && id !== 'inhaber') query('zugriff.lesen', { zugriff_id: id }).then((p) => (person = p), (e) => (detailFehler = e))
  })
  const eigen = $derived(!!person && person.email.trim().toLowerCase() === app.account?.email.trim().toLowerCase())
  async function setzen(r: Required<R>) {
    if (!person) return
    detailFehler = null
    try {
      const x = await command('zugriff.rechte_setzen', { zugriff_id: person.zugriff_id, rechte: r })
      warnungen = x.warnungen ?? []
      person = { ...person, ...x }
      toast(t('toast.gespeichert'))
      neu()
    } catch (e) {
      detailFehler = e
      person = await query('zugriff.lesen', { zugriff_id: person.zugriff_id }).catch(() => person)
    }
  }
  async function detailNurLesen(an: boolean) {
    if (!person) return
    detailFehler = null
    try {
      const x = await command('zugriff.nur_lesen', { zugriff_id: person.zugriff_id, nur_lesen: an })
      person = { ...person, ...x }
      neu()
    } catch (e) {
      detailFehler = e
    }
  }
</script>

<Refusal {error} />
{#if link}
  <div class="note" role="status">
    <p>{t('team.link.zeile', { wer: link.wer })}</p>
    <div class="secret"><code data-testid="einladungslink">{link.link}</code><button type="button" class="btn" onclick={() => kopieren(link!.link)}>{t('aktion.kopieren')}</button><button type="button" class="btn" onclick={() => (link = null)}>{t('aktion.fertig')}</button></div>
  </div>
{/if}
<Table label={t('konto.tab.team')} columns={cols} liste="team.liste" {reload}>
  {#snippet cell(z, c)}
    {#if c.key === 'name' && person_(z)}<a href={`${basis}/${z.id}`}>{z.name || z.email}</a>{#if z.name}{' '}<span class="quiet small">{z.email}</span>{/if}
    {:else if c.key === 'name'}{z.name || z.email}{#if z.name && z.art !== 'einladung'}{' '}<span class="quiet small">{z.email}</span>{/if}
    {:else}<Glosse text={c.value(z)} />{/if}
  {/snippet}
  {#snippet actions(z)}
    <span class="actions left">
      {#if z.art === 'einladung' && z.zustand !== 'zurueckgezogen'}
        <!-- Without SMTP a pending invitation is passed on by its link only; "Erneut senden" renews an expired one. -->
        {#if z.zustand === 'offen' && app.links.zustellung !== 'smtp'}<button type="button" class="link-btn" onclick={() => linkHolen(z)}>{t('team.link')}<span class="sr"> {z.email}</span></button>
        {:else}<button type="button" class="link-btn" onclick={() => erneut(z)}>{t('team.erneut')}<span class="sr"> {z.email}</span></button>{/if}
        <button type="button" class="link-btn" onclick={() => zurueck(z)}>{t('team.zurueckziehen')}<span class="sr"> {z.email}</span></button>
      {:else if darf(z)}
        {#if z.nur_lesen}
          <button type="button" class="link-btn" onclick={() => nurLesen(z, false)}>{t('team.rechte_geben')}<span class="sr"> {z.name}</span></button>
        {:else}
          <button type="button" class="link-btn" onclick={() => nurLesen(z, true)} use:tip={t('team.nur_lesen.tip')}>{t('team.nur_lesen')}<span class="sr"> {z.name}</span></button>
        {/if}
        <button type="button" class="link-btn" onclick={() => ((entziehen = { id: z.id, name: z.name || z.email }), (frage = true))}>{t('team.entziehen')}<span class="sr"> {z.name}</span></button>
      {/if}
    </span>
  {/snippet}
</Table>
<p class="actions left"><a class="btn primary" href={`${basis}/neu`}>{t('team.erteilen')}</a><span class="quiet">{t('team.erteilen.zeile')}</span></p>
{#if app.meiner?.art === 'inhaber'}<p><a class="quiet" href={`${basis}/inhaber`}>{t('ih.title')}</a></p>{/if}

{#if s[2] === 'neu'}
  <Sheet title={erteilt ? t('team.link.titel') : t('team.erteilen')} close={basis} {trail}>
    {#if erteilt}
      <p role="status">{t('team.link.zeile', { wer: erteilt.wer })}</p>
      <div class="secret"><code data-testid="einladungslink">{erteilt.link}</code><button type="button" class="btn" onclick={() => kopieren(erteilt!.link)}>{t('aktion.kopieren')}</button></div>
      <p class="quiet">{t('team.link.spaeter')}</p>
    {:else}
      <form id="team-neu" onsubmit={einladen}>
        <div class="field"><label for="t-email">{t('feld.email')}</label><input id="t-email" type="email" bind:value={email} required autocomplete="off" /></div>
        <fieldset class="field">
          <legend>{t('team.wer')}</legend>
          {#each ['teammitglied', 'berater'] as const as k (k)}
            <label class="check"><input type="radio" name="art" value={k} bind:group={art} /> <span use:tip={t(`team.art.${k}.tip`)}>{t(`team.art.${k}`)}</span></label>
          {/each}
        </fieldset>
        {#if art === 'berater'}
          <div class="field"><label for="t-beruf"><span use:tip={t('team.beruf.tip')}>{t('team.beruf')}</span> <span class="quiet small">· {t('beruf.selbst')}</span></label>
            <select id="t-beruf" bind:value={beruf} required><option value="" disabled>{t('beruf.waehlen')}</option>{#each BERUFE as b (b)}<option value={b}>{t(`beruf.${b}`)}</option>{/each}</select>
          </div>
        {/if}
        <h3>{t('team.rechte')}</h3>
        <Rechte bind:rechte={neuR} freigabeFest={!inhaber()} berater={art === 'berater'} />
        {#if art === 'berater'}<p class="note">{t('team.berater.verantwortung')}</p>{/if}
        <p class="quiet">{t('team.neu.zeile')}</p>
        <Refusal error={fehler} />
      </form>
    {/if}
    {#snippet foot()}
      {#if erteilt}<a class="btn primary" href={basis}>{t('aktion.fertig')}</a>
      {:else}<a class="btn" href={basis}>{t('aktion.abbrechen')}</a><button class="btn primary" form="team-neu" disabled={busy}>{t('team.einladen')}</button>{/if}
    {/snippet}
  </Sheet>
{:else if s[2] === 'inhaber'}
  <Sheet title={t('ih.title')} close={basis} {trail}>
    {#if kandidaten.length}
      <div class="field">
        <label for="ih-an">{t('ih.an')}</label>
        <select id="ih-an" bind:value={an}><option value="" disabled>{t('ih.waehlen')}</option>{#each kandidaten as z (z.id)}<option value={z.id}>{z.name || z.email}</option>{/each}</select>
      </div>
      {#if anName}<p>{t('ih.folge', { name: anName.name || anName.email, mandant: app.mandant?.anzeigename ?? '' })}</p>{/if}
    {:else}
      <p>{t('ih.niemand')}</p>
    {/if}
    <Refusal error={ihFehler} />
    {#snippet foot()}
      <a class="btn" href={basis}>{t('aktion.abbrechen')}</a>
      <button type="button" class="btn primary" disabled={!anName || busy} onclick={uebertragen}>{t('ih.title')}</button>
    {/snippet}
  </Sheet>
{:else if s[2]}
  <Sheet title={person?.name || person?.email || t('konto.tab.team')} sub={person ? t(`team.art.${person.art}`) : undefined} close={basis} {trail}>
    <Refusal error={detailFehler} />
    {#if person}
      <dl class="kv">
        <div><dt>{t('feld.email')}</dt><dd>{person.email}</dd></div>
        {#if person.beruf}<div><dt><span use:tip={t('team.beruf.tip')}>{t('team.beruf')}</span></dt><dd>{t(`beruf.${person.beruf}`)} · {t('beruf.selbst')}</dd></div>{/if}
        <div><dt>{t('team.aktiv')}</dt><dd>{person.zuletzt_aktiv ? datum(person.zuletzt_aktiv, true) : t('team.nie')}</dd></div>
        <div><dt>{t('team.seit')}</dt><dd>{datum(person.erteilt_am)}</dd></div>
      </dl>
      <h3 use:tip={t('team.rechte.aendern.tip')}>{t('team.rechte')}</h3>
      {#if person.zustand === 'widerrufen'}
        <p>{t('team.widerrufen')}</p>
      {:else if eigen}
        <p class="quiet">{t('team.inhaber_fest')}</p>
      {:else if person.nur_lesen}
        <p>{t('team.ist_nur_lesen')} <button type="button" class="link-btn" onclick={() => detailNurLesen(false)}>{t('team.rechte_geben')}</button></p>
      {:else}
        {#key person.rechte}<Rechte rechte={{ verwalten: !!person.rechte.verwalten, freigabe: !!person.rechte.freigabe, lohn: !!person.rechte.lohn }} freigabeFest={!inhaber()} berater={person.art === 'berater'} onchange={setzen} />{/key}
        <p class="quiet">{t('team.sofort')}</p>
      {/if}
      <Warnungen {warnungen} />
      <h3>{t('team.verlauf')}</h3>
      {#if person.verlauf.length}
        <ul class="rows taten">
          {#each person.verlauf as e (e.seq)}
            <li class="row static"><span class="row-label">{datum(e.at, true)}</span><span class="row-value">{e.satz}{#if e.begruendung}{' · '}{e.begruendung}{/if}</span></li>
          {/each}
        </ul>
      {:else}
        <p class="quiet">{t('team.verlauf.leer')}</p>
      {/if}
    {/if}
    {#snippet foot()}
      {#if person && person.zustand === 'erteilt' && !eigen}
        <span class="quiet">{t('team.entziehen.folge')}</span>
        <button type="button" class="btn" onclick={() => ((entziehen = { id: person!.zugriff_id, name: person!.name || person!.email }), (frage = true))}>{t('team.entziehen')}</button>
      {:else}<a class="btn" href={basis}>{t('aktion.fertig')}</a>{/if}
    {/snippet}
  </Sheet>
{/if}

<Confirm
  bind:open={frage}
  title={t('team.entziehen.frage', { name: entziehen?.name ?? '' })}
  action={t('team.entziehen')}
  onconfirm={async () => {
    await command('zugriff.entziehen', { zugriff_id: entziehen!.id })
    toast(t('team.entzogen', { name: entziehen!.name }))
    neu()
    go(basis)
  }}
>
  <p>{t('team.entziehen.folge')}</p>
</Confirm>
