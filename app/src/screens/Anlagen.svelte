<script lang="ts">
  // Anlagenverzeichnis (#131, prototype #/auswertungen/anlagen): the assets of the year grouped by
  // treatment, "Nächster Schritt", the Rückfragen of the year, the Anlagenspiegel, and folded the
  // plan over the years, the limits and what depends on the person's case. One Anlage is a sheet
  // (/anlagen/:id) with its plan, the change of its useful life and its Abgang; a new entry comes
  // from the Buchung of its purchase (/anlagen/neu). Everything is computed by the instance.
  import { command, query, Problem, type QueryResult, type Warnung } from '../lib/api'
  import { t, datum } from '../lib/i18n.svelte'
  import { seg, route, href, go, setQuery } from '../lib/router.svelte'
  import { tip } from '../lib/tip'
  import { geld, cent, dezimal } from '../lib/buch'
  import { heute } from '../lib/mandant'
  import { toast } from '../lib/toast.svelte'
  import type { Key } from '../lib/strings'
  import Naechster from '../lib/Naechster.svelte'
  import Sheet from '../lib/Sheet.svelte'
  import Refusal from '../lib/Refusal.svelte'
  import Warnungen from '../lib/Warnungen.svelte'

  type V = QueryResult<'anlage.liste'>
  type A = V['anlagen'][number]
  type Vorschlag = { schluessel: string; bezeichnung?: string; jahre: number; herkunft: string; fundstelle: string; voll_im_ersten_jahr_zulaessig?: boolean }
  const base = '/auswertungen/anlagen'
  /** Cents of an amount of the instance (a decimal string or a number) or of a field. */
  const c = (x: string | number | null | undefined) => cent(x == null ? x : String(x))
  const s = $derived(seg())
  const jetzt = Number(heute().slice(0, 4))
  const JAHRE = [jetzt - 2, jetzt - 1, jetzt]
  // The year being closed is usually the last one; a year without rule data falls back to this one.
  let jahr = $state(Number(route.query.jahr) || jetzt - 1)
  let v = $state<V | null>(null)
  let error = $state<unknown>(null)
  let neu = $state(0)
  $effect(() => {
    void neu
    const j = jahr
    query('anlage.liste', { jahr: j }).then(
      (x) => ((v = x), (error = null)),
      (e) => {
        if (!route.query.jahr && j === jetzt - 1) jahr = jetzt
        else ((v = null), (error = e))
      },
    )
  })
  const waehle = (j: number) => {
    jahr = j
    setQuery({ jahr: String(j) })
  }
  const g = $derived(v?.grenzen as { aufwand: string; gwg: string; sammelposten: string } | undefined)
  const zeile = (a: A) => a.plan.find((p) => p.jahr === jahr)
  const afa = (a: A) => zeile(a)?.afa ?? '0'
  /** The book value at the end of the chosen year: the plan row, the cost before it, zero after it. */
  const buchwert = (a: A) => zeile(a)?.buchwert ?? (a.plan[0] && jahr < a.plan[0].jahr ? a.anschaffungskosten : '0')
  const liste = $derived((v?.anlagen ?? []).filter((a) => Number(a.lieferung.slice(0, 4)) <= jahr))
  const GRUPPEN = ['anlage', 'gwg', 'sammelposten'] as const
  const summe = (f: (a: A) => string | number) => liste.reduce((x, a) => x + (c(f(a)) ?? 0), 0)
  const nd = (a: A) =>
    a.behandlung === 'anlage'
      ? a.satz != null
        ? t('av6.satz', { satz: String(a.satz).replace('.', ',') })
        : a.jahre == null
          ? t('av6.keine_nd')
          : a.jahre === 1
            ? t('av.jahr1')
            : t('av.jahre', { n: a.jahre })
      : a.behandlung === 'sammelposten'
        ? t('av.jahre', { n: 5 })
        : '–'
  const vorgeschlagen = $derived(liste.filter((a) => zeile(a)?.zustand === 'vorgeschlagen'))
  const schritt = $derived(
    v?.offene_kaeufe.length
      ? { text: t('av.ns.offen', { n: v.offene_kaeufe.length, was: v.offene_kaeufe[0].text, betrag: geld(v.offene_kaeufe[0].betrag) }), action: t('av.ns.offen.do'), href: href(base + '/neu', { jahr: String(jahr) }), attn: true }
      : vorgeschlagen.length
        ? { text: t('av.ns.afa', { jahr, betrag: geld(vorgeschlagen.reduce((x, a) => x + (c(afa(a)) ?? 0), 0)) }), action: t('av.ns.afa.do'), href: `#/steuern/jahresabschluss/${jahr}/buchungen` }
        : { text: t('av.ns.fertig') },
  )
  /** Every year of a plan, with the sum of Abschreibung and book value. */
  const jahresplan = $derived.by(() => {
    const alle = v?.anlagen ?? []
    const jahre = [...new Set(alle.flatMap((a) => a.plan.map((p) => p.jahr)))].sort()
    return jahre.map((j) => {
      const teile = alle.flatMap((a) => a.plan.filter((p) => p.jahr === j).map((p) => ({ a, p })))
      return { jahr: j, teile, afa: teile.reduce((x, y) => x + (c(y.p.afa) ?? 0), 0) }
    })
  })
  const tag = (j: number, ende: boolean) => datum(`${j}-${ende ? '12-31' : '01-01'}`)

  // ---- one Anlage ----
  const a = $derived(s[2] && s[2] !== 'neu' ? v?.anlagen.find((x) => x.anlage_id === s[2]) : undefined)
  const close = $derived(href(base, { jahr: String(jahr) }))
  let ndAuf = $state(false)
  let ndJahre = $state(3)
  let ndHerkunft = $state<'eigene_schaetzung' | 'tabelle' | 'bmf_computer'>('eigene_schaetzung')
  let ndGrund = $state('')
  let sheetError = $state<unknown>(null)
  const afaGebucht = (x: A) => x.plan.some((p) => p.zustand === 'gebucht')
  async function ndSpeichern(e: SubmitEvent) {
    e.preventDefault()
    if (!a) return
    sheetError = null
    try {
      await command('anlage.nutzungsdauer_aendern', { anlage_id: a.anlage_id, jahre: ndJahre, herkunft: ndHerkunft, begruendung: ndGrund })
      ndAuf = false
      toast(t('av.nd.done'))
      neu++
    } catch (err) {
      sheetError = err
    }
  }
  /** An Anlage im Bau or an Anzahlung not completed yet. */
  const imBau = (x: A) => !x.im_bau && arten.some((k) => k.schluessel === x.art && k.afa === 'im_bau')
  let feDatum = $state(heute())
  let feArt = $state('')
  let feJahre = $state(10)
  let feGrund = $state('')
  let feWohnen = $state(false)
  let feBauantrag = $state('')
  let feErstes = $state(false)
  /** Completed into a building: its rate and first year instead of a useful life. */
  const feGeb = () => arten.find((k) => k.schluessel === feArt)?.afa === 'gebaeude'
  async function fertigstellen(e: SubmitEvent) {
    e.preventDefault()
    if (!a || !feArt) return
    sheetError = null
    try {
      const ohne = !feGeb() && arten.find((k) => k.schluessel === feArt)?.jahre == null
      await command('anlage.fertigstellen', {
        anlage_id: a.anlage_id,
        datum: feDatum,
        art: feArt,
        ...(ohne ? { jahre: feJahre, herkunft: 'eigene_schaetzung' as const, begruendung: feGrund.trim() } : {}),
        ...(feGeb()
          ? { gebaeude: { wohnzwecke: feWohnen, ...(feBauantrag ? { bauantrag: feBauantrag } : {}) }, ...(feErstes ? { erstes_jahr: 'volle_monate_mit_anschaffungsmonat' } : {}) }
          : {}),
      })
      toast(t('av6.fertig.done'))
      neu++
    } catch (err) {
      sheetError = err
    }
  }
  let abDatum = $state(heute())
  let abErloes = $state('')
  /** The Rückfrage of the Abgang: the candidates and their amounts as the instance named them; no answer preselected. */
  let zeitFrage = $state<{ z: string; betrag: string }[] | null>(null)
  let zeit = $state<string>('')
  let abWarn = $state<Warnung[] | undefined>()
  async function abgang(e: SubmitEvent) {
    e.preventDefault()
    if (!a) return
    sheetError = null
    try {
      const r = await command('anlage.abgang_erfassen', { anlage_id: a.anlage_id, datum: abDatum, erloes: dezimal(c(abErloes) ?? 0), ...(zeit ? { zeitanteil: zeit as 'tage' } : {}) })
      abWarn = r.warnungen
      zeitFrage = null
      zeit = ''
      toast(t('av.abgang.done'))
      neu++
    } catch (err) {
      const m = err instanceof Problem && err.code === 'validation' ? [...err.detail.matchAll(/(monate_mit_abgangsmonat|monate_ohne_abgangsmonat|tage): ([\d.]*\d,\d{2}|\d+\.\d{2})/g)] : []
      if (m.length) zeitFrage = m.map((x) => ({ z: x[1], betrag: x[2] }))
      else sheetError = err
    }
  }
  $effect(() => {
    void s[2]
    ;[ndAuf, zeitFrage, zeit, abWarn, sheetError] = [false, null, '', undefined, null]
  })

  // ---- a new entry ----
  let vorschlaege = $state<Vorschlag[]>([])
  $effect(() => {
    if (s[2] !== 'neu') return
    query('regelwerk.gueltig', { art: 'abschluss', kennung: 'nutzungsdauer', datum: `${jahr}-12-31` }).then(
      (r) => (vorschlaege = Array.isArray(r.inhalt) ? (r.inhalt as Vorschlag[]) : []),
      () => (vorschlaege = []),
    )
  })
  type Art = QueryResult<'anlage.arten'>['arten'][number]
  let arten = $state<Art[]>([])
  /** The kinds decide which fields the sheet asks: nothing of them before they are loaded. */
  let artenGeladen = $state(false)
  $effect(() => {
    if (s[2] === 'neu' || a)
      query('anlage.arten', {}).then(
        (r) => ((arten = r.arten), (artenGeladen = true)),
        () => ((arten = []), (artenGeladen = true)),
      )
  })
  let kaufId = $state('')
  /** A purchase is a line of a Buchung: Grund und Boden and Gebäude of one Buchung are two. */
  const kaufKey = (k: { buchung_id: string; konto: string }) => `${k.buchung_id}|${k.konto}`
  const kauf = $derived(v?.offene_kaeufe.find((k) => kaufKey(k) === kaufId) ?? v?.offene_kaeufe[0])
  let name = $state('')
  let lieferung = $state('')
  let selbst = $state<'' | 'ja' | 'nein'>('')
  let wahl = $state<'' | 'sofortabzug' | 'sammelposten'>('')
  let kategorie = $state('')
  let artKey = $state('')
  let wohnen = $state(false)
  let bauantrag = $state('')
  let fertigGeb = $state('')
  let ohneGub = $state(false)
  let erstes = $state(false)
  let jahre = $state(3)
  let grund = $state('')
  let voll = $state(false)
  $effect(() => {
    if (kauf) [name, lieferung, selbst, wahl] = [kauf.text, kauf.datum, '', '']
  })
  /** The kinds whose Konto the purchase is booked on; one of them preselected. */
  const artenDesKaufs = $derived(arten.filter((x) => x.konto === kauf?.konto))
  const artWahl = $derived(artenDesKaufs.find((x) => x.schluessel === artKey) ?? (artenDesKaufs.length === 1 ? artenDesKaufs[0] : undefined))
  const ak = $derived(c(kauf?.betrag) ?? 0)
  const art = $derived(!g || !kauf ? null : ak <= (c(g.aufwand) ?? 0) ? 'aufwand' : ak <= (c(g.sammelposten) ?? 0) ? 'klein' : 'anlage')
  /** The useful life is asked for an asset over its life (also one that is not usable on its own). */
  const mitNd = $derived((art === 'anlage' || (art === 'klein' && selbst === 'nein')) && (!artWahl || artWahl.afa === 'linear'))
  const gebaeude = $derived(artWahl?.afa === 'gebaeude')
  const ohneAfa = $derived(artWahl?.afa === 'keine' || artWahl?.afa === 'im_bau')
  const vs = $derived<Vorschlag | undefined>(
    artWahl?.jahre != null
      ? { schluessel: artWahl.schluessel, jahre: artWahl.jahre, herkunft: artWahl.herkunft ?? '', fundstelle: artWahl.fundstelle ?? '', voll_im_ersten_jahr_zulaessig: artWahl.voll_im_ersten_jahr_zulaessig }
      : artWahl
        ? undefined
        : vorschlaege.find((x) => x.schluessel === kategorie),
  )
  $effect(() => {
    if (vs) jahre = vs.jahre
  })
  const abweichung = $derived(mitNd && (!vs || jahre !== vs.jahre))
  const katName = (x: Vorschlag) => x.bezeichnung ?? (x.schluessel === 'computerhardware' ? 'Computerhardware' : x.schluessel === 'software' ? 'Software' : x.schluessel)
  const bereit = $derived(artenGeladen && !!kauf && !!name.trim() && art !== 'aufwand' && (!artenDesKaufs.length || !!artWahl) && (art !== 'klein' || (selbst !== '' && (selbst === 'nein' || !!v?.wahl_des_jahres || wahl !== ''))) && (!abweichung || (jahre > 0 && !!grund.trim())))
  let neuWarn = $state<Warnung[] | undefined>()
  async function anlegen(e: SubmitEvent) {
    e.preventDefault()
    if (!kauf || !bereit) return
    sheetError = null
    try {
      const r = await command('anlage.anlegen', {
        buchung_id: kauf.buchung_id,
        bezeichnung: name.trim(),
        lieferung,
        ...(kategorie && !artWahl ? { kategorie } : {}),
        ...(artWahl ? { art: artWahl.schluessel, konto: kauf.konto } : {}),
        ...(gebaeude
          ? {
              gebaeude: { wohnzwecke: wohnen, ohne_grund_und_boden: ohneGub, ...(bauantrag ? { bauantrag } : {}), ...(fertigGeb ? { fertigstellung: fertigGeb } : {}) },
              ...(erstes ? { erstes_jahr: 'volle_monate_mit_anschaffungsmonat' } : {}),
            }
          : {}),
        ...(art === 'klein' ? { selbstaendig_nutzbar: selbst === 'ja' } : {}),
        ...(art === 'klein' && selbst === 'ja' && !v?.wahl_des_jahres ? { wahl_des_jahres: wahl } : {}),
        ...(mitNd && abweichung ? { jahre, herkunft: 'eigene_schaetzung' as const, begruendung: grund.trim() } : {}),
        ...(voll ? { voll_im_ersten_jahr: true } : {}),
      })
      neuWarn = r.warnungen
      toast(t('av.neu.done'))
      neu++
      go(`${base}/${r.anlage_id}`, { jahr: String(jahr) })
    } catch (err) {
      sheetError = err
    }
  }
</script>

<div class="kopf">
  <h2 class="titel"><span use:tip={t('av.titel.tip')}>{t('av.titel')}</span></h2>
  <div class="seg" role="group" aria-label={t('av.jahr')}>
    {#each JAHRE as j (j)}<button type="button" class="btn" aria-pressed={jahr === j} onclick={() => waehle(j)}>{j}</button>{/each}
  </div>
</div>
<Refusal {error} />
{#if !v && !error}<p class="quiet" role="status">{t('au.laedt')}</p>{/if}

{#if v}
  <Naechster {...schritt} />
  {#if neuWarn && !a}<Warnungen warnungen={neuWarn} />{/if}

  {#if liste.length}
    <div class="table">
      <table aria-label={t('av.titel')}>
        <thead>
          <tr>
            <th scope="col">{t('av.col.anlage')}</th>
            <th scope="col"><span use:tip={t('av.col.datum.tip')}>{t('av.col.datum')}</span></th>
            <th scope="col" class="num"><span use:tip={t('av.col.ak.tip')}>{t('av.col.ak')}</span></th>
            <th scope="col" class="num">{t('av.col.nd')}</th>
            <th scope="col" class="num">{t('av.col.afa', { jahr })}</th>
            <th scope="col" class="num">{t('av.col.bw', { datum: tag(jahr, true) })}</th>
          </tr>
        </thead>
        {#each GRUPPEN as gr (gr)}
          {@const teil = liste.filter((x) => x.behandlung === gr)}
          {#if teil.length}
            <tbody>
              <tr class="gruppe"><th scope="rowgroup" colspan="6"><span use:tip={t(`av.g.${gr}.tip` as Key)}>{t(`av.g.${gr}` as Key)}</span></th></tr>
              {#each teil as x (x.anlage_id)}
                <tr>
                  <td class="first"><a href={href(`${base}/${x.anlage_id}`, { jahr: String(jahr) })}>{x.bezeichnung}</a>{#if x.abgang}<span class="quiet"> · {t('av.abgang.am', { datum: datum(x.abgang) })}</span>{/if}</td>
                  <td>{datum(x.lieferung)}</td>
                  <td class="num"><span class="m-lab">{t('av.col.ak')}:&nbsp;</span>{geld(x.anschaffungskosten)}</td>
                  <td class="num"><span class="m-lab">{t('av.col.nd')}:&nbsp;</span>{nd(x)}</td>
                  <td class="num"><span class="m-lab">{t('av.col.afa', { jahr })}:&nbsp;</span>{geld(afa(x))}</td>
                  <td class="num amount">{geld(buchwert(x))}</td>
                </tr>
              {/each}
            </tbody>
          {/if}
        {/each}
        <tfoot>
          <tr class="summe">
            <td colspan="2">{t('av.summe')}</td>
            <td class="num">{geld(summe((x) => x.anschaffungskosten))}</td>
            <td></td>
            <td class="num">{geld(summe(afa))}</td>
            <td class="num" data-testid="av-buchwert">{geld(summe(buchwert))}</td>
          </tr>
        </tfoot>
      </table>
    </div>
  {:else}
    <p class="quiet">{t('av.leer')}</p>
  {/if}
  <p class="actions left"><a class="btn" href={href(base + '/neu', { jahr: String(jahr) })}>{t('av.neu')}</a></p>

  {#if g}
    <p class="small">{v.wahl_des_jahres ? t('av.wahl', { jahr, wahl: t(`av.wahl.${v.wahl_des_jahres}` as Key), von: geld(g.aufwand), bis: geld(g.sammelposten) }) : t('av.wahl.offen', { jahr, von: geld(g.aufwand), bis: geld(g.sammelposten) })}</p>
  {/if}

  {#each v.anlagenspiegel as sp (sp.position)}
    <section class="block">
      <h3><span use:tip={t('av.sp.tip')}>{t('av.sp', { jahr })}</span></h3>
      <dl class="spiegel">
        <div><dt>{t('av.sp.akAnfang', { datum: tag(jahr, false) })}</dt><dd>{geld(sp.anschaffungskosten_beginn)}</dd></div>
        <div><dt>{t('av.sp.zugaenge')}</dt><dd>{geld(sp.zugaenge)}</dd></div>
        <div><dt>{t('av.sp.abgaenge')}</dt><dd>{geld(sp.abgaenge)}</dd></div>
        {#if c(sp.umbuchungen)}<div><dt>{t('av6.sp.umbuchungen')}</dt><dd>{geld(sp.umbuchungen)}</dd></div>{/if}
        <div class="strong"><dt>{t('av.sp.akEnde', { datum: tag(jahr, true) })}</dt><dd>{geld(sp.anschaffungskosten_ende)}</dd></div>
        <div><dt>{t('av.sp.abAnfang', { datum: tag(jahr, false) })}</dt><dd>{geld(sp.abschreibungen_beginn)}</dd></div>
        <div><dt>{t('av.sp.abJahr')}</dt><dd>{geld(sp.abschreibungen_jahr)}</dd></div>
        {#if c(sp.abschreibungen_abgaenge)}<div><dt>{t('av.sp.abAbgang')}</dt><dd>{geld(sp.abschreibungen_abgaenge)}</dd></div>{/if}
        <div class="strong"><dt>{t('av.sp.abEnde', { datum: tag(jahr, true) })}</dt><dd>{geld(sp.abschreibungen_ende)}</dd></div>
        <div class="strong"><dt>{t('av.sp.bw', { datum: tag(jahr, true) })}</dt><dd>{geld(sp.buchwert_ende)}</dd></div>
        <div><dt>{t('av.sp.bw', { datum: tag(jahr - 1, true) })}</dt><dd>{geld(sp.buchwert_vorjahr)}</dd></div>
      </dl>
    </section>
  {/each}

  <details class="block">
    <summary>{t('av.plan')}</summary>
    <ul class="plain plan">
      {#each jahresplan as r (r.jahr)}
        <li><strong>{r.jahr}</strong><span class="quiet">{r.teile.map((x) => `${x.a.bezeichnung} ${geld(x.p.afa)}`).join(' · ')}</span><span class="num">{geld(r.afa)}</span></li>
      {/each}
    </ul>
  </details>
  {#if g}
    <details class="block">
      <summary>{t('av.grenzen')}</summary>
      <dl class="kv">
        <div><dt>{t('av.gr.aufwand', { bis: geld(g.aufwand) })}</dt><dd>{t('av.gr.aufwand.v')}</dd></div>
        <div><dt>{t('av.gr.gwg', { von: geld(g.aufwand), bis: geld(g.gwg) })}</dt><dd>{t('av.gr.gwg.v')}</dd></div>
        <div><dt>{t('av.gr.sammel', { von: geld(g.gwg), bis: geld(g.sammelposten) })}</dt><dd>{t('av.gr.sammel.v')}</dd></div>
        <div><dt>{t('av.gr.afa', { von: geld(g.sammelposten) })}</dt><dd>{t('av.gr.afa.v')}</dd></div>
      </dl>
    </details>
  {/if}
  <details class="block">
    <summary>{t('av.fall')}</summary>
    <ul>
      <li>{t('av.fall.nd')}</li>
      <li>{t('av.fall.selbst')}</li>
      <li>{t('av.fall.abgang')}</li>
    </ul>
  </details>
{/if}

{#if a}
  {@const x = a}
  <Sheet title={x.bezeichnung} sub={`${t(`av.g.${x.behandlung}` as Key)} · ${t('av.col.bw', { datum: tag(jahr, true) })} ${geld(buchwert(x))}`} {close} trail={[[t('av.titel'), close]]}>
    <dl class="kv">
      <div><dt>{t('av.col.datum')}</dt><dd>{datum(x.lieferung)}</dd></div>
      <div><dt>{t('av.col.ak')}</dt><dd>{geld(x.anschaffungskosten)}</dd></div>
      <div><dt>{t('av.beleg')}</dt><dd><a href={`#/auswertungen/journal/${x.buchung_id}`}>{t('av.beleg')}</a></dd></div>
      <div><dt>{t('av.behandlung')}</dt><dd><span use:tip={t(`av.g.${x.behandlung}.tip` as Key)}>{t(`av.g.${x.behandlung}` as Key)}</span></dd></div>
      {#if x.behandlung === 'anlage'}
        <div><dt>{t('av.col.nd')}</dt><dd>{nd(x)}{#if x.herkunft}{' · '}{t(`av.herkunft.${x.herkunft}` as Key)}{/if}</dd></div>
        {#if x.begruendung}<div><dt>{t('av.begruendung')}</dt><dd>{x.begruendung}</dd></div>{/if}
      {/if}
    </dl>
    <Warnungen warnungen={neuWarn} />
    <Refusal error={sheetError} />
    {#if imBau(x)}
      <form class="form" onsubmit={fertigstellen}>
        <h3><span use:tip={t('av6.fertig.tip')}>{t('av6.fertig')}</span></h3>
        <div class="field"><label for="fe-datum">{t('av6.fertig.datum')}</label><input id="fe-datum" type="date" min={x.lieferung} bind:value={feDatum} required /></div>
        <div class="field"><label for="fe-art">{t('av6.fertig.art')}</label>
          <select id="fe-art" bind:value={feArt} required>
            <option value="">{t('av6.art.keine')}</option>
            {#each arten.filter((k) => k.afa === 'linear' || k.afa === 'gebaeude') as k (k.schluessel)}<option value={k.schluessel}>{k.bezeichnung}</option>{/each}
          </select>
        </div>
        {#if feGeb()}
          <label class="check"><input type="checkbox" bind:checked={feWohnen} /> <span>{t('av6.geb.wohnen')}</span></label>
          {#if !feWohnen}<div class="field"><label for="fe-bauantrag">{t('av6.geb.bauantrag')}</label><input id="fe-bauantrag" type="date" bind:value={feBauantrag} /></div>{/if}
          <label class="check"><input type="checkbox" bind:checked={feErstes} /> <span>{t('b7.fertig.erstes')}</span></label>
        {:else if feArt && arten.find((k) => k.schluessel === feArt)?.jahre == null}
          <div class="field"><label for="fe-jahre">{t('av.nd.jahre')}</label><input id="fe-jahre" type="number" min="1" max="50" bind:value={feJahre} required /></div>
          <div class="field"><label for="fe-grund"><span use:tip={t('av.neu.grund.tip')}>{t('av.neu.grund')}</span></label><input id="fe-grund" bind:value={feGrund} required autocomplete="off" placeholder={t('av.nd.grund.ph')} /></div>
        {/if}
        <div class="actions left"><button class="btn primary" disabled={!feArt}>{t('av6.fertig.do')}</button></div>
      </form>
    {/if}
    {#if x.behandlung === 'anlage' && !x.abgang && !imBau(x) && x.jahre != null}
      {#if afaGebucht(x)}
        <p class="quiet">{t('av.nd.fest')}</p>
      {:else if !ndAuf}
        <p><button type="button" class="btn" onclick={() => ([ndJahre, ndHerkunft, ndGrund, ndAuf] = [x.jahre ?? 1, 'eigene_schaetzung', '', true])}>{t('av.nd.aendern')}</button></p>
      {:else}
        <form class="form" onsubmit={ndSpeichern}>
          <div class="field"><label for="nd-herkunft">{t('av.nd.woher')}</label>
            <select id="nd-herkunft" bind:value={ndHerkunft}>
              {#each ['eigene_schaetzung', 'tabelle', 'bmf_computer'] as h (h)}<option value={h}>{t(`av.herkunft.${h}` as Key)}</option>{/each}
            </select>
          </div>
          <div class="field"><label for="nd-jahre">{t('av.nd.jahre')}</label><input id="nd-jahre" type="number" min="1" max="50" bind:value={ndJahre} required /></div>
          <div class="field"><label for="nd-grund">{t('av.begruendung')}</label><input id="nd-grund" bind:value={ndGrund} required autocomplete="off" placeholder={t('av.nd.grund.ph')} /></div>
          <div class="actions left">
            <button class="btn primary" disabled={ndJahre === x.jahre || !ndGrund.trim()}>{t('aktion.speichern')}</button>
            <button type="button" class="btn" onclick={() => (ndAuf = false)}>{t('aktion.abbrechen')}</button>
          </div>
        </form>
      {/if}
    {/if}

    <h3>{t('av.plan.eins')}</h3>
    <div class="table">
      <table aria-label={t('av.plan.eins')}>
        <thead><tr><th scope="col">{t('av.plan.jahr')}</th><th scope="col" class="num">{t('av.plan.afa')}</th><th scope="col" class="num">{t('av.plan.bw')}</th><th scope="col">{t('av.plan.stand')}</th></tr></thead>
        <tbody>
          {#each x.plan as p (p.jahr)}
            <tr>
              <td class="first">{p.jahr}</td>
              <td class="num amount">{geld(p.afa)}</td>
              <td class="num"><span class="m-lab">{t('av.plan.bw')}:&nbsp;</span>{geld(p.buchwert)}</td>
              <td>{#if p.zustand === 'vorgeschlagen'}<a href={`#/steuern/jahresabschluss/${p.jahr}/buchungen`}>{t('av.st.vorgeschlagen')}</a>{:else}{t(`av.st.${p.zustand}` as Key)}{/if}</td>
            </tr>
          {/each}
        </tbody>
      </table>
    </div>

    <h3>{t('av.abgang')}</h3>
    {#if x.abgang}
      <dl class="kv">
        <div><dt>{t('av.abgang.tag')}</dt><dd>{datum(x.abgang)}</dd></div>
        <div><dt>{t('av.abgang.erloes')}</dt><dd>{geld(x.erloes)}</dd></div>
        {#if x.behandlung === 'anlage'}<div><dt>{t('av.abgang.rest')}</dt><dd>{geld(x.plan.at(-1)?.buchwert)}</dd></div>{/if}
      </dl>
      <Warnungen warnungen={abWarn} />
      {#if !abWarn?.length}<p class="note">{t(x.behandlung === 'sammelposten' ? 'av.sammel.bleibt' : 'av.abgang.hand')}</p>{/if}
    {:else}
      <form class="form" onsubmit={abgang}>
        <div class="field"><label for="ab-tag">{t('av.abgang.tag')}</label><input id="ab-tag" type="date" min={x.lieferung} bind:value={abDatum} required /></div>
        <div class="field"><label for="ab-erloes">{t('av.abgang.erloes')}</label><input id="ab-erloes" inputmode="decimal" bind:value={abErloes} placeholder="0,00" /></div>
        {#if zeitFrage}
          <fieldset class="frage">
            <legend>{t('av.abgang.zeit')}</legend>
            <p class="quiet">{t('av.abgang.zeit.line')}</p>
            {#each zeitFrage as z (z.z)}
              <label class="check"><input type="radio" name="zeitanteil" value={z.z} bind:group={zeit} /> <span>{t(`av.zeit.${z.z}` as Key)}: {geld(c(z.betrag))}</span></label>
            {/each}
          </fieldset>
        {/if}
        <div class="actions left"><button class="btn" disabled={!!zeitFrage && !zeit}>{t('av.abgang.do')}</button></div>
      </form>
    {/if}
  </Sheet>
{:else if s[2] === 'neu' && v}
  <Sheet title={t('av.neu')} sub={t('av.neu.line')} {close} trail={[[t('av.titel'), close]]}>
    {#if kauf}
      <form id="av-neu" class="form" onsubmit={anlegen}>
        <fieldset>
          <legend>{t('av.neu.kauf')}</legend>
          {#each v.offene_kaeufe as k (kaufKey(k))}
            <label class="check"><input type="radio" name="kauf" checked={kaufKey(kauf) === kaufKey(k)} onchange={() => (kaufId = kaufKey(k))} /> <span><strong>{k.text}</strong> · {geld(k.betrag)}<br /><span class="quiet">{datum(k.datum)} · {t('buchung.nummer', { n: k.nummer })} · {t('bank.konto', { konto: k.konto })}</span></span></label>
          {/each}
        </fieldset>
        <div class="field"><label for="neu-name">{t('av.neu.name')}</label><input id="neu-name" bind:value={name} required autocomplete="off" /></div>
        <div class="field"><label for="neu-lief"><span use:tip={t('av.col.datum.tip')}>{t('av.col.datum')}</span></label><input id="neu-lief" type="date" bind:value={lieferung} required /></div>
        {#if art === 'aufwand' && g}
          <p class="note">{t('av.neu.aufwand', { bis: geld(g.aufwand) })}</p>
        {:else if art === 'klein' && g}
          <fieldset>
            <legend><span use:tip={t('av.neu.selbst.tip')}>{t('av.neu.selbst')}</span></legend>
            <label class="check"><input type="radio" name="selbst" value="ja" bind:group={selbst} /> <span>{t('av.ja')}</span></label>
            <label class="check"><input type="radio" name="selbst" value="nein" bind:group={selbst} /> <span>{t('av.nein')}</span></label>
          </fieldset>
          {#if selbst === 'ja' && !v.wahl_des_jahres}
            <fieldset>
              <legend><span use:tip={t('av.neu.wahl.tip', { von: geld(g.aufwand), bis: geld(g.sammelposten) })}>{t('av.neu.wahl', { jahr: lieferung.slice(0, 4) })}</span></legend>
              <label class="check"><input type="radio" name="wahl" value="sofortabzug" bind:group={wahl} /> <span><strong>{t('av.wahl.sofortabzug')}</strong><br /><span class="quiet">{t('av.g.gwg.tip')}</span></span></label>
              <label class="check"><input type="radio" name="wahl" value="sammelposten" bind:group={wahl} /> <span><strong>{t('av.wahl.sammelposten')}</strong><br /><span class="quiet">{t('av.g.sammelposten.tip')}</span></span></label>
            </fieldset>
          {:else if selbst === 'ja' && v.wahl_des_jahres}
            <p class="small">{t('av.wahl', { jahr, wahl: t(`av.wahl.${v.wahl_des_jahres}` as Key), von: geld(g.aufwand), bis: geld(g.sammelposten) })}</p>
          {/if}
        {/if}
        {#if !artenGeladen}
          <p class="quiet" role="status">{t('au.laedt')}</p>
        {:else if artenDesKaufs.length > 1}
          <div class="field"><label for="neu-art"><span use:tip={t('av6.art.tip')}>{t('av.neu.kategorie')}</span></label>
            <select id="neu-art" bind:value={artKey} required>
              <option value="">{t('av6.art.keine')}</option>
              {#each artenDesKaufs as k (k.schluessel)}<option value={k.schluessel}>{k.bezeichnung}</option>{/each}
            </select>
          </div>
        {:else if artWahl}
          <p class="small"><span use:tip={t('av6.art.tip')}>{t('av.neu.kategorie')}</span>: {artWahl.bezeichnung}</p>
        {/if}
        {#if ohneAfa}<p class="note">{t('av6.keine_afa')}</p>{/if}
        {#if gebaeude}
          <label class="check"><input type="checkbox" bind:checked={wohnen} /> <span>{t('av6.geb.wohnen')}</span></label>
          {#if !wohnen}<div class="field"><label for="neu-bauantrag">{t('av6.geb.bauantrag')}</label><input id="neu-bauantrag" type="date" bind:value={bauantrag} /></div>{/if}
          <div class="field"><label for="neu-fertig">{t('av6.geb.fertig')}</label><input id="neu-fertig" type="date" bind:value={fertigGeb} /></div>
          <label class="check"><input type="checkbox" bind:checked={ohneGub} /> <span use:tip={t('av6.geb.ohne.tip')}>{t('av6.geb.ohne')}</span></label>
          <label class="check"><input type="checkbox" bind:checked={erstes} /> <span>{t('av6.geb.erstes')}</span></label>
        {/if}
        {#if mitNd && artenGeladen}
          {#if !artenDesKaufs.length}<div class="field"><label for="neu-kat">{t('av.neu.kategorie')}</label>
            <select id="neu-kat" bind:value={kategorie}>
              <option value="">{t('av.neu.kategorie.keine')}</option>
              {#each vorschlaege as k (k.schluessel)}<option value={k.schluessel}>{katName(k)}</option>{/each}
            </select>
          </div>{/if}
          {#if vs}<p class="small">{t('av.neu.vorschlag', { n: vs.jahre === 1 ? t('av.jahr1') : t('av.jahre', { n: vs.jahre }), herkunft: vs.herkunft, fundstelle: vs.fundstelle })}</p>{/if}
          <div class="field"><label for="neu-jahre">{t('av.nd.jahre')}</label><input id="neu-jahre" type="number" min="1" max="50" bind:value={jahre} required /></div>
          {#if abweichung}
            <div class="field"><label for="neu-grund"><span use:tip={t('av.neu.grund.tip')}>{t('av.neu.grund')}</span></label><input id="neu-grund" bind:value={grund} required autocomplete="off" placeholder={t('av.nd.grund.ph')} /></div>
          {/if}
          {#if vs?.voll_im_ersten_jahr_zulaessig && jahre === 1}
            <label class="check"><input type="checkbox" bind:checked={voll} /> <span use:tip={t('av.neu.voll.tip')}>{t('av.neu.voll')}</span></label>
          {/if}
        {/if}
        <Refusal error={sheetError} />
      </form>
    {:else}
      <p class="note">{t('av.neu.keine')}</p>
    {/if}
    {#snippet foot()}
      {#if kauf}<button class="btn primary" form="av-neu" disabled={!bereit}>{t('av.neu.do')}</button>{/if}
    {/snippet}
  </Sheet>
{/if}

<style>
  .m-lab {
    display: none;
  }
  .kopf {
    display: flex;
    flex-wrap: wrap;
    justify-content: space-between;
    align-items: center;
    gap: var(--s3);
  }
  .titel {
    margin: 0;
  }
  .seg {
    display: flex;
    gap: var(--s1);
  }
  .seg .btn[aria-pressed='true'] {
    background: var(--ink);
    color: var(--bg);
  }
  .num {
    text-align: right;
  }
  .block {
    margin-top: var(--s5);
  }
  .spiegel {
    max-width: 760px;
    margin: 0;
  }
  .spiegel > div,
  .plan > li {
    display: grid;
    grid-template-columns: minmax(0, 1fr) auto;
    gap: var(--s3);
    padding: var(--s2) 0;
    border-bottom: var(--hairline);
  }
  .plan > li {
    grid-template-columns: 4rem minmax(0, 1fr) auto;
  }
  .spiegel dd {
    margin: 0;
    text-align: right;
  }
  .strong {
    font-weight: var(--fw-semibold);
  }
  summary {
    cursor: pointer;
    font-weight: var(--fw-semibold);
    padding: var(--s2) 0;
  }
  @media (max-width: 760px) {
    .m-lab {
      display: inline;
    }
    .plan > li {
      grid-template-columns: minmax(0, 1fr) auto;
    }
    .plan > li > .quiet {
      grid-column: 1 / -1;
      grid-row: 2;
    }
  }
</style>
