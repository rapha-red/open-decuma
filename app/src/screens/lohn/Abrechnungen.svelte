<script lang="ts">
  // The Abrechnung of a month (Lohnlauf): before the run the preview from gross to net per person,
  // the day of the Lohnzahlung and "Monat abrechnen"; after it the stored Abrechnungen and "Lauf
  // korrigieren" (Storno of its Buchungen). The Lohnkonto of a person for the year and the
  // Entgeltbescheinigung of a person for the month as sheets, each with the PDF stored with the run.
  import { command, datei, query, type QueryResult, type Schemas } from '../../lib/api'
  import { speichern } from '../../lib/liste'
  import { t, datum, lang } from '../../lib/i18n.svelte'
  import { geld } from '../../lib/buch'
  import { href, route } from '../../lib/router.svelte'
  import { toast } from '../../lib/toast.svelte'
  import { dieserMonat, monatName, monatsende, naechster, type Arbeitnehmer } from '../../lib/lohn'
  import Sheet from '../../lib/Sheet.svelte'
  import Refusal from '../../lib/Refusal.svelte'
  import Warnungen from '../../lib/Warnungen.svelte'
  import Confirm from '../../lib/Confirm.svelte'
  import Icon from '../../lib/Icon.svelte'

  let { id }: { id?: string } = $props()
  const monat = $derived(/^\d{4}-\d{2}$/.test(route.query.monat ?? '') ? route.query.monat : dieserMonat())
  const ZU = $derived(href('/lohn/abrechnungen', { monat: route.query.monat }))

  let personen = $state<Arbeitnehmer[]>([])
  let lauf = $state<Schemas['LohnLauf'] | null>(null)
  let vorschau = $state<QueryResult<'payroll_run.preview'> | null>(null)
  let error = $state<unknown>(null)
  let geladen = $state(false)
  let warnungen = $state<{ code: string; text: string }[]>([])
  let ohneEinstellungen = $state(false)
  async function laden() {
    error = null
    ohneEinstellungen = false
    try {
      const [a, l] = await Promise.all([query('employee.list', {}), query('payroll_run.get', { month: monat })])
      personen = a.employee
      lauf = l.find((x) => !x.replaced) ?? null
      vorschau = lauf ? null : await query('payroll_run.preview', { month: monat })
    } catch (e) {
      error = e
      vorschau = null
      // Is it the missing settings? Then the refusal's step links to them.
      ohneEinstellungen = await query('payroll.settings', {}).then((x) => !x.staende.some((st) => st.valid_from <= monatsende(monat)), () => false)
    } finally {
      geladen = true
    }
  }
  laden()
  const ergebnis = $derived(lauf ? (lauf.result as Schemas['Monat']) : (vorschau?.result ?? null))
  /** The month's sums, computed by the instance. */
  const summen = $derived(lauf?.totals ?? vorschau?.totals)
  /** Parts not computed yet (open_parts, a value not final): their cells say so, never 0,00 €; the
   * month is not settled while one is open (the instance refuses it too). */
  const offen = $derived(ergebnis?.open_parts ?? [])
  const steuerOffen = (nr?: number) => offen.some((o) => (nr === undefined || o.person === nr) && /steuer/i.test(o.part))
  const svOffen = (nr?: number) => offen.some((o) => (nr === undefined || o.person === nr) && /versicherung|umlage/i.test(o.part))
  const zelle = (wert: Parameters<typeof geld>[0], nicht: boolean) => (nicht ? t('lohn.nicht_berechnet') : geld(wert))
  /** Notes of the Abrechnungen, once each (a Lohnsteuer computed under a transition rule). */
  const notes = $derived([...new Map((ergebnis?.abrechnungen ?? []).flatMap((a) => a.notes ?? []).map((n) => [n.code, n])).values()])
  const name = (nr: number) => personen.find((p) => p.personalnummer === nr)?.name ?? String(nr)
  const idVon = (nr: number) => personen.find((p) => p.personalnummer === nr)?.employee_id

  let lohnzahlung = $state('')
  $effect(() => {
    if (!lohnzahlung) lohnzahlung = monatsende(monat)
  })
  let busy = $state(false)
  async function abrechnen(e: SubmitEvent) {
    e.preventDefault()
    busy = true
    try {
      const r = await command('payroll_run.finalize', { month: monat, lohnzahlung })
      warnungen = r.warnings ?? []
      toast(t('lohn.lauf.ok', { monat: monatName(monat) }))
      await laden()
    } catch (x) {
      error = x
    } finally {
      busy = false
    }
  }
  let frage = $state(false)
  async function korrigieren() {
    const r = await command('payroll_run.correct', { month: monat })
    warnungen = r.warnings ?? []
    frage = false
    toast(t('lohn.lauf.korrigiert'))
    await laden()
  }

  // ---- Lohnkonto ----
  const kontoId = $derived(id?.startsWith('konto-') ? id.slice(6) : null)
  const jahr = $derived(+monat.slice(0, 4))
  let konto = $state<Schemas['Lohnkonto'] | null>(null)
  let kontoFehler = $state<unknown>(null)
  $effect(() => {
    if (!kontoId) return
    konto = null
    query('lohnkonto.get', { employee_id: kontoId, year: jahr }).then(
      (k) => (konto = k),
      (e) => (kontoFehler = e),
    )
  })
  async function pdf(f: { hash: string; file_name: string }) {
    try {
      speichern(await datei(`/v1/files/${f.hash}`), f.file_name)
    } catch (e) {
      kontoFehler = e
    }
  }

  // ---- Entgeltbescheinigung ----
  const scheinId = $derived(id?.startsWith('schein-') ? id.slice(7) : null)
  let schein = $state<Schemas['Entgeltbescheinigung'] | null>(null)
  $effect(() => {
    if (!scheinId) return
    schein = null
    kontoFehler = null
    query('entgeltbescheinigung.get', { employee_id: scheinId, month: monat }).then(
      (k) => (schein = k),
      (e) => (kontoFehler = e),
    )
  })
  const SPALTEN = ['brutto', 'lohnsteuer', 'solidaritaetszuschlag', 'kirchensteuer', 'krankenversicherung', 'rentenversicherung', 'arbeitslosenversicherung', 'pflegeversicherung', 'nettolohn'] as const
</script>

<nav class="monate" aria-label={t('lohn.lauf.monat')}>
  <a class="icon-btn" href={href('/lohn/abrechnungen', { monat: naechster(monat, -1) })} aria-label={t('lohn.lauf.vorher')}><Icon name="links" /></a>
  <h2 data-testid="monat">{monatName(monat)}</h2>
  <a class="icon-btn" href={href('/lohn/abrechnungen', { monat: naechster(monat, 1) })} aria-label={t('lohn.lauf.nachher')}><Icon name="right" /></a>
</nav>

<!-- a month without payroll settings: our own sentence and a link to the form (Meldungen holds it) -->
{#if ohneEinstellungen}
  <div class="refusal" role="alert" data-code="lohn_ohne_einstellungen" data-testid="lohn-ohne-einstellungen">
    <p>{t('lohn.ohne_einstellungen', { monat: monatName(monat) })}</p>
    <p class="next"><a class="btn" href="#/lohn/meldungen">{t('lohn.ohne_einstellungen.zu')}</a></p>
  </div>
{:else}
  <Refusal {error} />
{/if}
<Warnungen warnungen={[...(vorschau?.warnings ?? []), ...warnungen]} />

{#if geladen && ergebnis}
  {#if lauf}
    <p class="note" data-testid="lauf-stand"><span class="status an">{t('lohn.lauf.abgerechnet', { datum: datum(lauf.lohnzahlung) })}</span></p>
  {:else}
    <p class="lead small">{t('lohn.lauf.vorschau')}</p>
  {/if}
  {#if ergebnis.abrechnungen.length}
    <div class="table lauf">
      <table aria-label={t('lohn.lauf.titel', { monat: monatName(monat) })}>
        <thead>
          <tr>
            <th scope="col">{t('lohn.p.name')}</th>
            <th scope="col" class="num">{t('lohn.c.brutto')}</th>
            <th scope="col" class="num">{t('lohn.c.lst')}</th>
            <th scope="col" class="num">{t('lohn.c.soli')}</th>
            <th scope="col" class="num">{t('lohn.c.kist')}</th>
            <th scope="col" class="num">{t('lohn.c.sv')}</th>
            <th scope="col" class="num">{t('lohn.c.netto')}</th>
            <th scope="col" class="num">{t('lohn.c.kosten')}</th>
          </tr>
        </thead>
        <tbody>
          {#each ergebnis.abrechnungen as a (a.nr)}
            <tr>
              <td class="first">{#if idVon(a.nr)}<a href={href(`/lohn/abrechnungen/konto-${idVon(a.nr)}`, { monat: route.query.monat })}>{name(a.nr)}</a>{#if lauf}<br /><a class="small" href={href(`/lohn/abrechnungen/schein-${idVon(a.nr)}`, { monat: route.query.monat })} data-testid="schein-link">{t('lohn.eb')}</a>{/if}{:else}{name(a.nr)}{/if}</td>
              <td class="num" data-label={t('lohn.c.brutto')}>{geld(a.brutto)}</td>
              <td class="num" data-label={t('lohn.c.lst')}>{zelle(a.lohnsteuer, steuerOffen(a.nr))}</td>
              <td class="num" data-label={t('lohn.c.soli')}>{zelle(a.solidaritaetszuschlag, steuerOffen(a.nr))}</td>
              <td class="num" data-label={t('lohn.c.kist')}>{zelle(a.kirchensteuer, steuerOffen(a.nr))}</td>
              <td class="num" data-label={t('lohn.c.sv')}>{zelle(a.arbeitnehmeranteil, svOffen(a.nr))}</td>
              <td class="num amount" data-label={t('lohn.c.netto')}>{zelle(a.nettolohn, steuerOffen(a.nr) || svOffen(a.nr))}</td>
              <td class="num" data-label={t('lohn.c.kosten')}>{zelle(a.gesamtkosten, steuerOffen(a.nr) || svOffen(a.nr))}</td>
            </tr>
          {/each}
        </tbody>
        <tfoot>
          <tr class="sum">
            <td class="first">{t('lohn.c.summe')}</td>
            <td class="num" data-label={t('lohn.c.brutto')}>{geld(summen?.gross)}</td>
            <td class="num" data-label={t('lohn.c.lst')}>{zelle(summen?.lohnsteuer, steuerOffen())}</td>
            <td class="num" data-label={t('lohn.c.soli')}>{zelle(summen?.solidaritaetszuschlag, steuerOffen())}</td>
            <td class="num" data-label={t('lohn.c.kist')}>{zelle(summen?.kirchensteuer, steuerOffen())}</td>
            <td class="num" data-label={t('lohn.c.sv')}>{zelle(summen?.employee_share, svOffen())}</td>
            <td class="num amount" data-testid="summe-netto">{zelle(summen?.net_pay, offen.length > 0)}</td>
            <td class="num" data-label={t('lohn.c.kosten')}>{zelle(summen?.total_costs, offen.length > 0)}</td>
          </tr>
        </tfoot>
      </table>
    </div>
    {#each notes as n (n.code)}<p class="small" data-testid="lauf-hinweis">{lang() === 'de' ? n.text_de : n.text}</p>{/each}
    {#if ergebnis.abrechnungen.some((a) => Number(a.kirchensteuer) > 0)}<p class="small quiet" data-testid="kist-methode">{t('lohn.kist.methode')}</p>{/if}
  {:else}
    <p class="lead">{t('lohn.lauf.niemand')}</p>
  {/if}

  {#if lauf}
    <p class="actions left">
      <a class="btn" href="#/lohn/meldungen">{t('lohn.lauf.zur_anmeldung')}</a>
      <button type="button" class="link-btn" onclick={() => (frage = true)}>{t('lohn.lauf.korrigieren')}</button>
    </p>
    <Confirm bind:open={frage} title={t('lohn.lauf.korrigieren.frage', { monat: monatName(monat) })} action={t('lohn.lauf.korrigieren')} onconfirm={korrigieren}>
      <p>{t('lohn.lauf.korrigieren.zeile')}</p>
    </Confirm>
  {:else if ergebnis.abrechnungen.length}
    <form class="abrechnen" onsubmit={abrechnen}>
      <label class="field"><span>{t('lohn.lauf.lohnzahlung')}</span><input type="date" bind:value={lohnzahlung} min={monat + '-01'} max={monatsende(monat)} required /></label>
      <button class="btn primary" disabled={busy || offen.length > 0}>{t('lohn.lauf.abrechnen')}</button>
      {#if offen.length}<p class="small quiet" data-testid="lauf-offen">{t('lohn.lauf.offen')}</p>{/if}
    </form>
    <p class="small quiet">{t('lohn.lauf.zeile')}</p>
  {/if}
{/if}

{#if kontoId}
  <Sheet title={konto ? t('lohn.konto.titel', { name: konto.name, jahr }) : t('lohn.konto')} sub={konto ? t('lohn.p.nr', { nr: konto.personalnummer }) : undefined} close={ZU.slice(1)} trail={[[t('nav.lohn'), ZU]]} wide>
    <Refusal error={kontoFehler} />
    {#if konto}
      {#if konto.rows.length}
        <!-- svelte-ignore a11y_no_noninteractive_tabindex (a scrolling region is reached by keyboard) -->
        <div class="scroll" tabindex="0" role="region" aria-label={t("lohn.konto")}>
          <table class="lk" aria-label={t('lohn.konto.titel', { name: konto.name, jahr })}>
            <thead>
              <tr><th scope="col">{t('lohn.k.monat')}</th><th scope="col">{t('lohn.k.tag')}</th>{#each SPALTEN as k (k)}<th scope="col" class="num">{t(`lohn.k.${k}`)}</th>{/each}</tr>
            </thead>
            <tbody>
              {#each konto.rows as z (z.month)}
                <tr><td>{monatName(z.month)}</td><td>{datum(z.lohnzahlung)}</td>{#each SPALTEN as k (k)}<td class="num">{geld(z[k])}</td>{/each}</tr>
              {/each}
            </tbody>
            <tfoot>
              <tr class="sum"><td>{jahr}</td><td></td>{#each SPALTEN as k (k)}<td class="num" data-testid={'konto-summe-' + k}>{geld(konto.total[k])}</td>{/each}</tr>
            </tfoot>
          </table>
        </div>
      {:else}
        <p>{t('lohn.konto.leer', { jahr })}</p>
      {/if}
      <p class="small quiet">{t('lohn.konto.zeile')}</p>
      {#if konto.retain_until}<p class="small" data-testid="aufbewahren">{t('lohn.konto.aufbewahren', { datum: datum(konto.retain_until) })}</p>{/if}
    {/if}
    {#snippet foot()}{#if konto?.file}{@const f = konto.file}<button type="button" class="btn" onclick={() => pdf(f)}><Icon name="runterladen" size={16} /> {t('lohn.pdf')}</button>{/if}{/snippet}
  </Sheet>
{/if}

{#if scheinId}
  {@const wer = personen.find((p) => p.employee_id === scheinId)?.name ?? ''}
  <Sheet title={t('lohn.eb.titel', { monat: monatName(monat), name: wer })} sub={schein?.marking} close={ZU.slice(1)} trail={[[t('nav.lohn'), ZU]]} wide>
    <Refusal error={kontoFehler} />
    {#if schein}
      <p class="small quiet">{t('lohn.eb.zeile')}</p>
      <!-- svelte-ignore a11y_no_noninteractive_tabindex (a scrolling region is reached by keyboard) -->
      <div class="table" tabindex="0" role="region" aria-label={t('lohn.eb')}>
        <table class="eb" aria-label={t('lohn.eb')}>
          <thead><tr><th scope="col">{t('lohn.eb.vorschrift')}</th><th scope="col">{t('lohn.eb.angabe')}</th><th scope="col" class="num">{t('lohn.eb.wert')}</th></tr></thead>
          <tbody>
            {#each schein.items as i, n (n)}
              <tr>
                <td class="small quiet">{i.provision}</td>
                <td>{i.label}</td>
                <td class="num" data-testid="eb-wert">{#if !i.value}<span class="attn-text">{t('lohn.eb.fehlt')}</span>{:else if /^-?\d+\.\d\d$/.test(i.value)}{geld(i.value)}{:else if /^\d{4}-\d\d-\d\d$/.test(i.value)}{datum(i.value)}{:else}{i.value}{/if}</td>
              </tr>
            {/each}
          </tbody>
        </table>
      </div>
    {/if}
    {#snippet foot()}{#if schein}{@const f = schein.file}<button type="button" class="btn primary" onclick={() => pdf(f)} data-testid="eb-pdf"><Icon name="runterladen" size={16} /> {t('lohn.pdf')}</button>{/if}{/snippet}
  </Sheet>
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
  .abrechnen {
    display: flex;
    flex-wrap: wrap;
    gap: var(--s3);
    align-items: flex-end;
    margin-top: var(--s4);
  }
  .sum td {
    font-weight: var(--fw-semibold);
  }
  /* eleven columns: compact cells fit 1280; narrower, the region scrolls and a shadow at the
     edge shows there is more (the shadows ride on the content, so they vanish at its end) */
  .scroll {
    overflow-x: auto;
    background:
      linear-gradient(to right, var(--bg) 30%, transparent) left / 24px 100% no-repeat local,
      linear-gradient(to left, var(--bg) 30%, transparent) right / 24px 100% no-repeat local,
      radial-gradient(farthest-side at 0 50%, rgb(0 0 0 / 0.14), transparent) left / 10px 100% no-repeat scroll,
      radial-gradient(farthest-side at 100% 50%, rgb(0 0 0 / 0.14), transparent) right / 10px 100% no-repeat scroll;
  }
  .lk {
    background: transparent;
  }
  .lk th,
  .lk td {
    white-space: nowrap;
    padding-inline: var(--s2);
    font-size: var(--fs-sm);
  }
  /* on the phone the table becomes two-line rows: each amount names its column */
  @media (max-width: 760px) {
    .lauf :global(td[data-label]:not(.amount)::before) {
      content: attr(data-label) ' ';
    }
  }
</style>
