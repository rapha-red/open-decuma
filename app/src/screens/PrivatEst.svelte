<script lang="ts">
  // Interview of the Einkommensteuererklärung (Privat 1), full screen: one topic per step, each a
  // route (#/privat/est/<schritt>), a column per Person, the estimate and "Dieser Abschnitt" beside
  // the fields moving with every entry, the sources as links below the fields, "Später
  // weitermachen" in the top line. Every write is a Command; every figure comes from the instance.
  import { command, query, hochladen } from '../lib/api'
  import { t } from '../lib/i18n.svelte'
  import { go, seg } from '../lib/router.svelte'
  import { tip } from '../lib/tip'
  import type { Key } from '../lib/strings'
  import { est, laden, tun, setze, angaben, feld, betrag, eur, zwei, vorname, offen, punkt, SCHRITTE, QUELLEN, KB, ERGEBNIS, JAHR, pfad, type Schritt, type Angabe } from '../lib/est.svelte'
  import Icon from '../lib/Icon.svelte'
  import Quelle from '../lib/Quelle.svelte'
  import Refusal from '../lib/Refusal.svelte'
  import Warnungen from '../lib/Warnungen.svelte'
  import EstZurueck from '../lib/EstZurueck.svelte'
  import HomeOfficeDays from '../lib/HomeOfficeDays.svelte'

  laden()
  const e = $derived(est.e)
  const ersterOffen = $derived(e?.abschnitte.find((a) => !a.done && (SCHRITTE as readonly string[]).includes(a.abschnitt))?.abschnitt as Schritt | undefined)
  const id = $derived<Schritt>((SCHRITTE as readonly string[]).includes(seg()[2] ?? '') ? (seg()[2] as Schritt) : (ersterOffen ?? 'personen'))
  const nr = $derived(SCHRITTE.indexOf(id))
  const ihr = $derived(zwei(e))
  /** Per Person: the home-office days are stored for both sides (HomeOfficeDays). */
  let hoGesetzt = $state<Record<string, boolean>>({})
  /** "ihr" for two Personen, "du" for one: the `.ihr` variant of a key when there is one. */
  const tz = (k: string, v: Record<string, string | number> = {}) => t((ihr ? k : k + '.du') as Key, v)
  /** the bar of steps scrolls (phone): keep the current one in view */
  let leiste = $state<HTMLElement>()
  $effect(() => {
    id
    leiste?.querySelector('[aria-current]')?.scrollIntoView({ inline: 'center', block: 'nearest' })
  })
  const erledigt = (x: string) => !!e?.abschnitte.find((a) => a.abschnitt === x)?.done
  const fertig = $derived(e ? e.abschnitte.filter((a) => a.done).length : 0)

  // "Dieser Abschnitt": the outcome with and without the section's Angaben, after every change.
  let wirkung = $state<string | null>(null)
  $effect(() => {
    const abschnitt = id
    void e
    wirkung = null
    if (!e || abschnitt === 'personen' || abschnitt === 'pruefung') return
    query('tax_return.effect', { year: JAHR, abschnitt }).then(
      (r) => abschnitt === id && (wirkung = String(r.wirkung)),
      () => {},
    )
  })

  let heading = $state<HTMLElement>()
  $effect(() => {
    void id
    heading?.focus()
  })

  async function weiter(ev: SubmitEvent) {
    ev.preventDefault()
    const r = await tun(() => command('tax_return.set_section', { year: JAHR, abschnitt: id, done: true }))
    if (r) go(id === 'pruefung' ? ERGEBNIS : pfad(SCHRITTE[nr + 1]))
  }

  /** Files one Beleg and links it to the Angabe it supports. */
  async function belegZu(art: string, bezug: string | null, files: FileList | null, aufwand?: string) {
    if (!files?.length) return
    est.error = null
    try {
      const seiten = []
      for (const f of files) seiten.push((await hochladen(f)).hash)
      const r = await command('beleg.deliver', { pages: seiten, channel: 'app' }, { idempotencyKey: crypto.randomUUID() })
      await setze(art, bezug, {}, aufwand, r.beleg_id)
    } catch (x) {
      est.error = x
    }
  }

  const lsb = (p: string) => (e ? angaben(e, 'lohnsteuerbescheinigung', p)[0] : undefined)
  const arbeit = (p: string) => (e ? angaben(e, 'arbeit', p)[0] : undefined)
  const vorsorge = (p: string) => (e ? angaben(e, 'vorsorge', p)[0] : undefined)
  const aufwand = (art: string) => (e ? angaben(e, 'aufwand', null, art)[0] : undefined)
  const kinder = $derived(e?.stamm.filter((s) => s.kind === 'kind') ?? [])
  const LSB = [
    ['bruttoarbeitslohn', 'nr3'],
    ['lohnsteuer', 'nr4'],
    ['solidaritaetszuschlag', 'nr5'],
    ['kirchensteuer', 'nr6'],
    ['rv_arbeitgeber', 'nr22a'],
    ['rv_arbeitnehmer', 'nr23a'],
    ['kv', 'nr25'],
    ['pv', 'nr26'],
    ['av', 'nr27'],
  ] as const
  const ganz = (s: string) => Math.max(0, Math.floor(Number(s) || 0))
  const kid = (x: string) => 'f-' + x.replace(/[^a-z0-9]/gi, '-')
</script>

{#snippet geldfeld(fid: string, k: string, a: Angabe | undefined, schreibe: (v: string) => void, wer = '')}
  <label class="field" for={kid(fid)}>
    <span><span class="term" use:tip={t(`es.f.${k}.tip` as Key)}>{t(`es.f.${k}` as Key)}</span>{#if wer}<span class="sr"> {wer}</span>{/if}</span>
    <span class="eingabe"><input id={kid(fid)} inputmode="decimal" autocomplete="off" value={a ? feld(a, fid.split(':')[0]) : ''} onchange={(ev) => schreibe(betrag(ev.currentTarget.value))} /><span aria-hidden="true">€</span></span>
  </label>
{/snippet}
{#snippet zahlfeld(fid: string, k: string, wert: string, schreibe: (v: number) => void, einheit: string, wer = '')}
  <label class="field" for={kid(fid)}>
    <span><span class="term" use:tip={t(`es.f.${k}.tip` as Key)}>{t(`es.f.${k}` as Key)}</span>{#if wer}<span class="sr"> {wer}</span>{/if}</span>
    <span class="eingabe"><input id={kid(fid)} type="number" min="0" step="1" value={wert} onchange={(ev) => schreibe(ganz(ev.currentTarget.value))} /><span aria-hidden="true">{einheit}</span></span>
  </label>
{/snippet}
{#snippet janein(name: string, frage: string, wert: string, schreibe: (v: boolean) => void)}
  <fieldset class="frage" data-frage={name}>
    <legend><span class="status attn">{t('es.frage')}</span> {frage}</legend>
    <label class="check"><input type="radio" {name} checked={wert === 'true'} onchange={() => schreibe(true)} /> {t('es.ja')}</label>
    <label class="check"><input type="radio" {name} checked={wert === 'false'} onchange={() => schreibe(false)} /> {t('es.nein')}</label>
  </fieldset>
{/snippet}
{#snippet merke(text: string, fall = false)}
  <p class="merke small">{#if fall}<span class="status attn">{t('es.fall')}</span>{/if} {text}</p>
{/snippet}

<div class="frame">
  <header class="top">
    <span class="wordmark"><img class="wm" src="/wordmark.svg" alt="Decuma" width="134" height="26" /></span>
    <span class="small was">{t('pv.title')} · {t('es.step', { n: nr + 1, of: SCHRITTE.length })}</span>
    <a class="quiet" href="#/startseite">{t('es.later')}</a>
  </header>
  <div class="fortschritt" role="progressbar" aria-valuemin="0" aria-valuemax={e?.abschnitte.length ?? 1} aria-valuenow={fertig} aria-label={t('es.fortschritt', { n: fertig, m: e?.abschnitte.length ?? 0 })}><span style="width: {e ? (fertig / e.abschnitte.length) * 100 : 0}%"></span></div>
  <nav class="schritte" aria-label={t('es.schritte')} bind:this={leiste}>
    {#each SCHRITTE as x, i (x)}
      <a href={pfad(x)} aria-current={x === id ? 'step' : undefined}><span class="nr" class:ok={erledigt(x)}>{#if erledigt(x)}<Icon name="check" size={12} />{:else}{i + 1}{/if}</span>{t(`es.s.${x}` as Key)}</a>
    {/each}
  </nav>

  {#if !e}
    <main class="cols"><Refusal error={est.error} /></main>
  {:else}
    <main class="cols">
      <section class="ergebnis" aria-live="polite">
        <p class="label"><span class="term" use:tip={t('es.schaetzung.tip')}>{t(e.einfach.direction === 'nachzahlung' ? 'es.nachzahlung' : 'es.erstattung')}</span></p>
        {#if e.einfach.amount === null || e.einfach.amount === undefined}<EstZurueck {e} />{:else}<p class="hero" data-testid="schaetzung">{eur(String(e.einfach.amount).replace('-', ''))}</p>{/if}
        {#if id === 'personen' && e.einfach.vergleich}
          <p class="dieser">{e.einfach.vergleich}</p>
        {:else if wirkung !== null}
          <p class="dieser" data-testid="dieser"><span class="term" use:tip={t('es.dieser.tip')}>{t('es.dieser')}</span> <strong>{Number(wirkung) > 0 ? '+' : ''}{eur(wirkung)}</strong></p>
        {/if}
        <p class="small quiet">{e.schaetzung}</p>
        <a class="small" href={ERGEBNIS}>{t('es.ergebnis.open')}</a>
      </section>

      {#key id}
        <form class="flow" onsubmit={weiter}>
          <h1 tabindex="-1" bind:this={heading}>{tz(`es.s.${id}.q`)}</h1>
          <p class="quiet">{tz(`es.s.${id}.sub`)}</p>
          <Warnungen warnungen={est.warnungen} />
          <Refusal error={est.error} />

          {#if id === 'personen'}
            <ul class="plain wer">
              {#each e.persons as p (p.id)}<li><strong>{p.name}</strong></li>{/each}
              <li><span>{t('es.pe.kinder', { n: kinder.length })}</span> <a href={pfad('kinder')}>{t('es.s.kinder')}</a></li>
            </ul>
            <p class="small"><a href="#/konto/unternehmen/haushalt">{t('es.pe.konto')}</a></p>
            {#if ihr}
              <label class="field" for="person-a"><span><span class="term" use:tip={t('es.pe.person_a.tip')}>{t('es.pe.person_a')}</span></span>
                <select id="person-a" value={e.persons[0].id} onchange={(ev) => tun(() => command('tax_return.configure', { year: JAHR, person_a: ev.currentTarget.value }))}>{#each e.persons as p (p.id)}<option value={p.id}>{p.name}</option>{/each}</select>
              </label>
              <fieldset>
                <legend class="label"><span class="term" use:tip={t('es.pe.wahl.tip')}>{t('es.pe.wahl')}</span></legend>
                {#each [['zusammenveranlagung', e.result.zusammen], ['einzelveranlagung_ehegatten', null]] as const as [art, z] (art)}
                  <label class="opt" class:on={e.selected === art}>
                    <input type="radio" name="veranlagung" value={art} checked={e.selected === art} disabled={art === 'zusammenveranlagung' && !e.zusammen_moeglich} onchange={() => tun(() => command('tax_return.configure', { year: JAHR, veranlagungsart: art }))} />
                    <span><strong>{t(`es.art.${art}` as Key)}</strong><br /><span class="small">{t(`es.art.${art}.line` as Key)}</span></span>
                    <span class="num">{eur(z ? Number(z.festzusetzende_einkommensteuer) + Number(z.solidaritaetszuschlag) : Number(e.result.individually_total?.tax ?? 0))}</span>
                  </label>
                {/each}
              </fieldset>
              <p class="small">{t('es.pe.keine')}</p>
              {#if e.selected === 'einzelveranlagung_ehegatten'}
                <label class="field" for="split-35a"><span><span class="term" use:tip={t('es.pe.35a.tip')}>{t('es.pe.35a', { name: vorname(e.persons[0].name) })}</span></span>
                  <span class="eingabe"><input id="split-35a" type="number" min="0" max="100" step="1" placeholder="50" value={e.aufteilung_35a_a == null ? '' : Math.round(Number(e.aufteilung_35a_a) * 100)} onchange={(ev) => tun(() => command('tax_return.configure', { year: JAHR, aufteilung_35a_a: ev.currentTarget.value === '' ? null : String(Math.min(100, Math.max(0, Number(ev.currentTarget.value))) / 100) }))} /><span aria-hidden="true">%</span></span>
                </label>
                <button type="button" class="link-btn" onclick={() => tun(() => command('tax_return.configure', { year: JAHR, aufteilung_35a_a: null }))}>{t('es.pe.35a.haelfte')}</button>
              {/if}
              {@render merke(t('es.pe.getrennt'), true)}
            {/if}
            <fieldset>
              <legend class="label">{tz('es.pe.ausserhalb')}</legend>
              {#each e.ausserhalb_fragen as f (f.key)}
                {@const an = e.ausserhalb}
                <label class="check"><input type="checkbox" checked={an.includes(f.key)} onchange={(ev) => tun(() => command('tax_return.configure', { year: JAHR, ausserhalb: ev.currentTarget.checked ? [...an, f.key] : an.filter((x) => x !== f.key) }))} /> <span>{f.question}</span></label>
              {/each}
              {#if e.incomplete}<p class="note attn">{t('es.pe.unvollstaendig')}</p>{/if}
            </fieldset>
          {:else if id === 'arbeit'}
            <div class="spalten">
              {#each e.persons as p (p.id)}
                {@const a = lsb(p.id)}
                <section class="person">
                  <h2>{vorname(p.name)}</h2>
                  {#if a?.beleg_ids.length}
                    {@const neu = e.belege.find((b) => b.angabe_id === a.id)?.read.some((g) => !g.uebernommen)}
                    <p><span class="status {neu ? 'attn' : 'an'}">{t(neu ? 'es.ar.gelesen' : 'es.ar.abgelegt')}</span> <a href={'#/belege/' + a.beleg_ids[0]}>{t(neu ? 'es.ar.pruefen' : 'es.ansehen')}</a></p>
                  {:else}
                    <label class="ablage small"><Icon name="hochladen" size={16} /> {t('es.ar.drop', { name: vorname(p.name) })}<input class="sr" type="file" accept="application/pdf,image/*" onchange={(ev) => belegZu('lohnsteuerbescheinigung', p.id, ev.currentTarget.files)} /></label>
                    <p class="small quiet">{t('es.ar.oder')}</p>
                  {/if}
                  {#each LSB as [k, n] (k)}{@render geldfeld(`${k}:${p.id}`, 'lsb.' + n, a, (v) => setze('lohnsteuerbescheinigung', p.id, { [k]: v }), p.name)}{/each}
                  {#if offen(e, 'mehrere_arbeitgeber_zeitgleich', p.id) || feld(arbeit(p.id), 'zeitgleich_mehrere_arbeitgeber')}
                    {@render janein('zeitgleich-' + p.id, punkt(e, 'mehrere_arbeitgeber_zeitgleich', p.id)?.text ?? t('es.frage'), feld(arbeit(p.id), 'zeitgleich_mehrere_arbeitgeber'), (v) => setze('arbeit', p.id, { zeitgleich_mehrere_arbeitgeber: v }))}
                  {/if}
                </section>
              {/each}
            </div>
            <p class="small">{t('es.ar.finanzamt')}</p>
          {:else if id === 'wege'}
            <div class="spalten">
              {#each e.persons as p (p.id)}
                {@const a = arbeit(p.id)}
                <section class="person">
                  <h2>{vorname(p.name)}</h2>
                  {@render zahlfeld(`km:${p.id}`, 'km', feld(a, 'entfernung_km'), (x) => setze('arbeit', p.id, { entfernung_km: x }), 'km', p.name)}
                  {@render zahlfeld(`tage:${p.id}`, 'tageBetrieb', feld(a, 'arbeitstage'), (x) => setze('arbeit', p.id, { arbeitstage: x }), t('es.tage'), p.name)}
                  <label class="check"><input type="checkbox" checked={feld(a, 'kraftwagen') !== 'false'} onchange={(ev) => setze('arbeit', p.id, { kraftwagen: ev.currentTarget.checked })} /> <span class="term" use:tip={t('es.f.pkw.tip')}>{t('es.f.pkw')}</span><span class="sr"> {p.name}</span></label>
                  <!-- Once the days for both sides are stored, they alone count: the older field would disagree. -->
                  {#if !hoGesetzt[p.id]}{@render zahlfeld(`ho:${p.id}`, 'tageHomeoffice', feld(a, 'tage_zu_hause'), (x) => setze('arbeit', p.id, { tage_zu_hause: x }), t('es.tage'), p.name)}{/if}
                  <HomeOfficeDays person={p.id} jahr={e.year} onsaved={laden} klappbar ongesetzt={(x) => (hoGesetzt[p.id] = x)} />
                </section>
              {/each}
            </div>
            {@render merke(t('es.we.staette'), true)}
          {:else if id === 'arbeitsmittel'}
            <div class="spalten">
              {#each e.persons as p (p.id)}
                {@const a = arbeit(p.id)}
                <section class="person">
                  <h2>{vorname(p.name)}</h2>
                  {#each ['arbeitsmittel', 'fortbildung', 'kontofuehrung', 'weitere_werbungskosten'] as k (k)}{@render geldfeld(`${k}:${p.id}`, k, a, (v) => setze('arbeit', p.id, { [k]: v }), p.name)}{/each}
                </section>
              {/each}
            </div>
            {@render merke(t('es.am.anteil'))}
          {:else if id === 'vorsorge'}
            <table class="tbl">
              <caption class="label">{t('es.vo.aus')}</caption>
              <thead><tr><th scope="col">{t('es.vo.nummer')}</th>{#each e.persons as p (p.id)}<th scope="col" class="num">{vorname(p.name)}</th>{/each}</tr></thead>
              <tbody>
                {#each LSB.slice(4) as [k, n] (k)}<tr><th scope="row"><span class="term" use:tip={t(`es.f.lsb.${n}.tip` as Key)}>{t(`es.f.lsb.${n}` as Key)}</span></th>{#each e.persons as p (p.id)}<td class="num">{eur(String((lsb(p.id)?.werte as Record<string, string> | undefined)?.[k] ?? 0))}</td>{/each}</tr>{/each}
              </tbody>
            </table>
            <p class="small"><a href={pfad('arbeit')}>{t('es.vo.aendern')}</a></p>
            {#each e.persons as p (p.id)}
              {#if offen(e, 'vorsorge_zuschuss_frage', p.id) || feld(vorsorge(p.id), 'zuschuss')}
                {@render janein('zuschuss-' + p.id, (ihr ? p.name + ': ' : '') + (punkt(e, 'vorsorge_zuschuss_frage', p.id)?.text ?? t('es.frage')), feld(vorsorge(p.id), 'zuschuss'), (v) => setze('vorsorge', p.id, { zuschuss: v }))}
              {/if}
            {/each}
            {@render geldfeld('betrag:sonstige', 'haftpflicht', aufwand('sonstige_vorsorge'), (v) => setze('aufwand', null, { betrag: v }, 'sonstige_vorsorge'))}
            {@render merke(t('es.vo.nicht'))}
          {:else if id === 'kinder'}
            {#each kinder as k (k.id)}
              {@const w = k.werte as { name: string; monate?: number }}
              <section class="person">
                <h2>{w.name}</h2>
                <label class="field" for={'geb-' + k.id}><span>{t('es.ki.geburt')}<span class="sr"> {w.name}</span></span><input id={'geb-' + k.id} type="date" value={(w as { geburtsdatum?: string }).geburtsdatum ?? ''} onchange={(ev) => tun(() => command('private.set_master_record', { id: k.id, kind: 'kind', werte: { ...w, geburtsdatum: ev.currentTarget.value || null } }))} /></label>
                {@render zahlfeld(`monate:${k.id}`, 'monate', String(w.monate ?? 12), (x) => tun(() => command('private.set_master_record', { id: k.id, kind: 'kind', werte: { ...w, monate: Math.min(12, x) } })), t('es.monate'), w.name)}
                <button type="button" class="btn" onclick={() => tun(() => command('private.remove_master_record', { id: k.id }))}>{t('es.ki.entfernen', { name: w.name })}</button>
              </section>
            {/each}
            <div class="neu">
              <label class="field" for="kind-name"><span>{t('es.ki.name')}</span><input id="kind-name" autocomplete="off" /></label>
              <button type="button" class="btn" onclick={() => { const el = document.getElementById('kind-name') as HTMLInputElement; const name = el.value.trim(); if (name) tun(() => command('private.set_master_record', { kind: 'kind', werte: { name } })).then(() => (el.value = '')) }}>{t('es.ki.hinzu')}</button>
            </div>
            {#each ['kinderbetreuung_ohne_kind', 'kinderbetreuung_alter'] as c (c)}{#if offen(e, c)}<p class="note attn" data-frage={c}><span class="status attn">{t('es.frage')}</span> {e.offene_punkte.find((x) => x.code === c)?.text}</p>{/if}{/each}
            {#if kinder.length && aufwand('kinderbetreuung')}
              <label class="field" for="kibe-kind"><span>{t('es.ki.fuer')}</span>
                <select id="kibe-kind" value={feld(aufwand('kinderbetreuung'), 'kind')} onchange={(ev) => setze('aufwand', null, { kind: ev.currentTarget.value || null }, 'kinderbetreuung')}><option value=""></option>{#each kinder as k (k.id)}<option value={k.id}>{(k.werte as { name: string }).name}</option>{/each}</select>
              </label>
            {/if}
            {@render geldfeld('betrag:kibe', 'hort', aufwand('kinderbetreuung'), (v) => setze('aufwand', null, { betrag: v }, 'kinderbetreuung'))}
            <label class="check"><input type="checkbox" checked={feld(aufwand('kinderbetreuung'), 'ueberweisung') !== 'false'} onchange={(ev) => setze('aufwand', null, { ueberweisung: ev.currentTarget.checked }, 'kinderbetreuung')} /> <span>{t('es.f.ueberweisung')}</span></label>
            {@render merke(t('es.ki.vor'))}
            {@render merke(t('es.ki.fall'), true)}
          {:else if id === 'spenden'}
            {@render geldfeld('betrag:spende', 'spenden', aufwand('spende'), (v) => setze('aufwand', null, { betrag: v }, 'spende'))}
            <div class="spalten">
              {#each e.persons as p (p.id)}
                {@render geldfeld(`kirchensteuer_gezahlt:${p.id}`, 'kirchensteuer', vorsorge(p.id), (v) => setze('vorsorge', p.id, { kirchensteuer_gezahlt: v }), p.name)}
              {/each}
            </div>
            {@render merke(t('es.sp.weitere'))}
          {:else if id === 'haushalt'}
            {#each [['haushaltsnahe_dienstleistung', 'haushaltsnah'], ['handwerker', 'handwerker']] as const as [art, k] (art)}
              {@render geldfeld(`betrag:${art}`, k, aufwand(art), (v) => setze('aufwand', null, { betrag: v }, art))}
              <label class="check"><input type="checkbox" checked={feld(aufwand(art), 'ueberweisung') !== 'false'} onchange={(ev) => setze('aufwand', null, { ueberweisung: ev.currentTarget.checked }, art)} /> <span>{t('es.f.ueberweisung')}</span><span class="sr"> {t(`es.f.${k}` as Key)}</span></label>
            {/each}
            {@render merke(t('es.ha.vor'))}
            {@render merke(t('es.ha.fall'), true)}
          {:else if id === 'agb'}
            {@render geldfeld('betrag:krankheit', 'krankheit', aufwand('krankheitskosten'), (v) => setze('aufwand', null, { betrag: v }, 'krankheitskosten'))}
            {@render merke(t('es.ag.fall'), true)}
            {@render merke(t('es.ag.ohne'))}
          {:else}
            <ul class="plain liste">
              {#each e.abschnitte.filter((a) => a.abschnitt !== 'pruefung') as a (a.abschnitt)}
                <li><span>{t(`es.s.${a.abschnitt}` as Key)}</span><span class="status {a.done ? 'an' : 'attn'}">{t(a.done ? 'es.pr.fertig' : 'es.pr.offen')}</span><a href={(SCHRITTE as readonly string[]).includes(a.abschnitt) ? pfad(a.abschnitt) : '#/privat/est/anlagen'}>{t(a.done ? 'es.aendern' : 'es.oeffnen')}</a></li>
              {/each}
            </ul>
            {#if e.belege.some((b) => !b.da)}
              <h2 class="label">{t('eb.title')}</h2>
              <ul class="plain liste">{#each e.belege.filter((b) => !b.da) as b (b.angabe_id)}<li><span>{t('eb.fehlt', { was: b.kind })}</span><a href="#/belege">{t('es.oeffnen')}</a></li>{/each}</ul>
            {/if}
            <p class="small">{t('es.pr.punkte')} <a href={ERGEBNIS}>{t('es.ergebnis.open')}</a></p>
          {/if}

          <p class="small quellen">{t(QUELLEN[id].length > 1 ? 'es.quellen' : 'es.quelle')}: {#each QUELLEN[id] as k, i (k)}{#if i}{' · '}{/if}<Quelle kb={KB[k]} label={false} />{/each}</p>

          <div class="weiter">
            {#if nr > 0}<a class="btn large" href={pfad(SCHRITTE[nr - 1])}><Icon name="back" size={16} />{t('es.zurueck')}</a>{:else}<a class="btn large" href="#/startseite"><Icon name="back" size={16} />{t('nav.startseite')}</a>{/if}
            <button class="btn primary large">{t(id === 'pruefung' ? 'es.ergebnis.open' : 'es.weiter')}</button>
          </div>
        </form>
      {/key}
    </main>
  {/if}
</div>

<style>
  .frame {
    min-height: 100vh;
  }
  .top {
    display: flex;
    flex-wrap: wrap;
    gap: var(--s2) var(--s4);
    align-items: center;
    justify-content: space-between;
    padding: var(--s3) clamp(var(--s4), 5vw, var(--s7));
    border-bottom: var(--hairline);
  }
  .wordmark {
    display: inline-flex;
    gap: var(--s2);
    align-items: center;
    font-weight: var(--fw-semibold);
  }
  .fortschritt {
    height: 4px;
    background: var(--line);
  }
  .fortschritt span {
    display: block;
    height: 100%;
    background: var(--accent);
  }
  .schritte {
    display: flex;
    gap: var(--s1);
    overflow-x: auto;
    padding: var(--s2) clamp(var(--s4), 5vw, var(--s7));
    border-bottom: var(--hairline);
  }
  .schritte a {
    display: inline-flex;
    gap: var(--s2);
    align-items: center;
    padding: var(--s2) var(--s3);
    border-radius: 6px;
    white-space: nowrap;
    color: inherit;
    text-decoration: none;
    font-size: var(--fs-sm);
  }
  .schritte a[aria-current] {
    background: var(--surface-2, var(--line));
    font-weight: var(--fw-semibold);
  }
  .nr {
    display: inline-grid;
    place-items: center;
    width: 20px;
    height: 20px;
    border-radius: 50%;
    border: var(--hairline);
    font-size: 11px;
  }
  .nr.ok {
    background: var(--accent);
    border-color: var(--accent);
    color: var(--on-accent, #fff);
  }
  .cols {
    display: grid;
    grid-template-columns: minmax(0, 1fr) 300px;
    gap: var(--s6);
    max-width: 1100px;
    margin: 0 auto;
    padding: var(--s6) clamp(var(--s4), 5vw, var(--s7)) var(--s8);
  }
  .ergebnis {
    order: 2;
    position: sticky;
    top: var(--s4);
    align-self: start;
    display: grid;
    gap: var(--s2);
    padding: var(--s4);
    border: var(--hairline);
    border-radius: 8px;
  }
  .ergebnis p {
    margin: 0;
  }
  .hero {
    font-size: var(--fs-xl, 1.75rem);
    font-weight: var(--fw-semibold);
  }
  .flow {
    display: grid;
    gap: var(--s4);
    min-width: 0;
  }
  .flow h1 {
    margin: 0;
  }
  .spalten {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(240px, 1fr));
    gap: var(--s5);
  }
  .person {
    display: grid;
    gap: var(--s3);
    align-content: start;
  }
  .person h2 {
    margin: 0;
    font-size: var(--fs-md);
  }
  .eingabe {
    display: flex;
    gap: var(--s2);
    align-items: center;
  }
  .eingabe input {
    flex: 1;
    min-width: 0;
    text-align: right;
  }
  .ablage {
    display: flex;
    gap: var(--s2);
    align-items: center;
    padding: var(--s3);
    border: 1px dashed var(--line-strong, var(--line));
    border-radius: 8px;
    cursor: pointer;
  }
  .opt {
    display: grid;
    grid-template-columns: auto minmax(0, 1fr) auto;
    gap: var(--s3);
    align-items: start;
    padding: var(--s3);
    border: var(--hairline);
    border-radius: 8px;
    margin-bottom: var(--s2);
  }
  .opt.on {
    border-color: var(--accent);
  }
  fieldset {
    border: 0;
    margin: 0;
    padding: 0;
    display: grid;
    gap: var(--s2);
  }
  .plain {
    list-style: none;
    margin: 0;
    padding: 0;
  }
  .liste li,
  .wer li {
    display: flex;
    flex-wrap: wrap;
    gap: var(--s2) var(--s4);
    justify-content: space-between;
    padding: var(--s2) 0;
    border-bottom: var(--hairline);
  }
  .tbl {
    width: 100%;
    border-collapse: collapse;
  }
  .tbl th,
  .tbl td {
    padding: var(--s2) var(--s1);
    border-bottom: var(--hairline);
    text-align: left;
    font-weight: normal;
  }
  .tbl caption {
    text-align: left;
  }
  .tbl .num {
    text-align: right;
  }
  .neu {
    display: flex;
    flex-wrap: wrap;
    gap: var(--s3);
    align-items: end;
  }
  .frage {
    display: flex;
    flex-wrap: wrap;
    gap: var(--s2) var(--s4);
  }
  .frage legend {
    margin-bottom: var(--s2);
  }
  .merke {
    margin: 0;
  }
  .weiter {
    display: flex;
    flex-wrap: wrap;
    gap: var(--s3);
    justify-content: space-between;
  }
  @media (max-width: 860px) {
    .cols {
      grid-template-columns: minmax(0, 1fr);
      padding-top: var(--s4);
    }
    .ergebnis {
      order: 0;
      position: static;
    }
    .weiter .btn {
      flex: 1 1 100%;
      justify-content: center;
    }
  }
</style>
