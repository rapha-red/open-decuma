<script lang="ts">
  import Glosse from '../lib/Glosse.svelte'
  import { untrack } from 'svelte'
  // Einnahmen > Mahnungen: the overdue Rechnungen with level, next step and the sum with fees and
  // interest; one Rechnung's case (`/mahnungen/<rechnung_id>`) with every action and its history;
  // the settings (`/mahnungen/einstellungen`). Sending is external communication: it asks first.
  import { command, query, datei, type Warnung } from '../lib/api'
  import { t, datum } from '../lib/i18n.svelte'
  import { toast } from '../lib/toast.svelte'
  import { geld, cent } from '../lib/buch'
  import { speichern } from '../lib/liste'
  import { heute } from '../lib/mandant'
  import { wer } from '../lib/wer'
  import { punkt, WEGE, type Mahnfall, type Mahnwesen, type Mahnzeile } from '../lib/einnahmen.svelte'
  import type { Key } from '../lib/strings'
  import Table, { type Col } from '../lib/Table.svelte'
  import { liste as alle } from '../lib/liste'
  import Sheet from '../lib/Sheet.svelte'
  import Confirm from '../lib/Confirm.svelte'
  import Refusal from '../lib/Refusal.svelte'
  import Warnungen from '../lib/Warnungen.svelte'
  import Naechster from '../lib/Naechster.svelte'
  import Icon from '../lib/Icon.svelte'
  import MahnEinstellungen from './MahnEinstellungen.svelte'
  import Forderungsausfall from '../lib/Forderungsausfall.svelte'

  let { id }: { id?: string } = $props()
  const basis = '#/einnahmen/mahnungen'
  const trail = $derived<[string, string][]>([[t('nav.einnahmen'), '#/einnahmen'], [t('ein.tab.mahnungen'), basis]])

  let mw = $state<Mahnwesen | null>(null)
  const ladeMw = () => query('dunning.settings', {}).then((m) => (mw = m), () => {})
  ladeMw()
  let summe = $state<string | number>(0)
  let kunden = $state<{ geschaeftspartner_id: string; name: string }[]>([])
  alle<{ geschaeftspartner_id: string; name: string }>('business_partner.list', { filter: { role: ['kunde'] }, sort: 'name', seite: 1, pro: 500 }).then((r) => (kunden = r.rows), () => {})
  const cols = $derived<Col<Mahnzeile>[]>([
    { key: 'nummer', label: t('ma.rechnung'), value: (z) => z.nummer ?? '' },
    { key: 'kunde', label: t('re.kunde'), value: (z) => z.kunde },
    { key: 'faellig_am', label: t('re.faellig'), sort: true, date: true, value: (z) => datum(z.faellig_am) },
    { key: 'tage_ueberfaellig', label: t('ma.tage'), sort: true, value: (z) => String(z.tage_ueberfaellig) },
    { key: 'stufe', label: t('ma.stufe'), options: ['0', '1', '2', '3', '4'].map((s) => [s, s === '0' ? t('ma.stufe.keine') : t('ma.stufe.n', { n: s })]), value: (z) => (z.stufe === '0' || !z.stufe ? t('ma.stufe.keine') : t('ma.stufe.n', { n: z.stufe })) },
    { key: 'kunde_id', label: t('re.kunde'), hidden: true, combo: kunden.length > 12, options: kunden.map((k) => [k.geschaeftspartner_id, k.name] as [string, string]), value: () => '' },
    { key: 'schritt', label: t('ma.schritt'), value: (z) => z.naechster_schritt.text + (z.naechster_schritt.datum ? ` · ${datum(z.naechster_schritt.datum)}` : '') },
    { key: 'offen', label: t('ma.offen'), sort: true, value: (z) => geld(z.offen) },
  ])
  let reload = $state(0)
  $effect(() => {
    if (!id)
      untrack(() => {
        reload++
        ladeMw()
      })
  })
  async function automatisch(an: boolean) {
    if (!mw) return
    try {
      mw = await command('dunning.configure', { stufen: mw.stufen, verzugszinsen: mw.verzugszinsen, absender_email: mw.absender_email, vor_dem_senden_bestaetigen: mw.vor_dem_senden_bestaetigen, automatisch_erstellen: an } as never)
      toast(t('ma.gespeichert'))
    } catch (e) {
      error = e
    }
  }

  // ---- one case ----
  const fall = $derived(id && id !== 'einstellungen' ? id : null)
  let m = $state<Mahnfall | null>(null)
  let posten = $state<string | null>(null)
  let error = $state<unknown>(null)
  let warnungen = $state<Warnung[]>([])
  const laden = () =>
    query('dunning_case.get', { rechnung_id: fall! }).then(
      (x) => (m = x),
      (e) => (error = e),
    )
  $effect(() => {
    if (!fall) return
    m = null
    error = null
    warnungen = []
    laden()
    query('invoice.get', { rechnung_id: fall }).then((r) => (posten = r.posten_id ?? null), () => {})
  })
  async function tun(f: () => Promise<unknown>, ok: string) {
    error = null
    try {
      const r = (await f()) as { warnungen?: Warnung[] }
      warnungen = r?.warnungen ?? []
      toast(ok)
      await laden()
    } catch (e) {
      error = e
      await laden()
    }
  }
  const erstellen = () => tun(() => command('dunning_notice.create', { rechnung_id: fall! }), t('ma.erstellt'))
  const verwerfen = () => tun(() => command('dunning_notice.discard', { mahnung_id: m!.entwurf!.mahnung_id }), t('ma.verworfen'))
  let grund = $state('')
  const aussetzen = (e: SubmitEvent) => (e.preventDefault(), tun(() => command('dunning_case.suspend', { rechnung_id: fall!, grund: grund.trim() }), t('ma.ausgesetzt')).then(() => (grund = '')))
  const fortsetzen = () => tun(() => command('dunning_case.resume', { rechnung_id: fall! }), t('ma.fortgesetzt'))

  let ausfall = $state(false)
  let senden = $state(false)
  let zweite = $state(false)
  async function sendenJetzt(bestaetigt = false) {
    const r = await command('dunning_notice.send', { mahnung_id: m!.entwurf!.mahnung_id, bankdaten_alt_bestaetigt: bestaetigt || undefined })
    toast(t(r.zustand === 'nicht_zugestellt' ? 'ma.nicht_zugestellt' : 'ma.gesendet'))
    await laden()
  }
  // With bank data older than the due date, sending asks once more and names that date.
  const ersteFrage = async () => {
    if (m?.bankdaten.alt) {
      senden = false
      zweite = true
      return
    }
    await sendenJetzt()
  }
  let markieren = $state(false)
  const mk = $state({ datum: heute(), weg: 'post' as (typeof WEGE)[number] })
  async function markierenJetzt() {
    await command('dunning_notice.mark_as_sent', { mahnung_id: m!.entwurf!.mahnung_id, datum: mk.datum, weg: mk.weg })
    toast(t('ma.markiert'))
    await laden()
  }
  const gesamt = $derived(m ? (cent(String(m.offen)) ?? 0) + (cent(String(m.gebuehren)) ?? 0) + (cent(String(m.zinsen.betrag ?? 0)) ?? 0) : 0)
</script>

<div class="ueber">
  <div>
    <p class="label">{t('ma.summe')}</p>
    <p class="hero-betrag" data-testid="ma-summe">{geld(summe)}</p>
  </div>
  <a class="btn" href={basis + '/einstellungen'}>{t('ma.einstellungen')}</a>
</div>
{#if mw}
  <ol class="stufen">{#each mw.stufen as s, i (i)}<li><strong>{t('ma.stufe.n', { n: i + 1 })}</strong> <span class="quiet">{t('ma.nach', { n: s.tage })}{s.gebuehr ? `, ${t('ma.gebuehr.n', { betrag: geld(s.gebuehr) })}` : ''}</span></li>{/each}</ol>
  <div class="auto">
    <label class="switch"><input type="checkbox" role="switch" checked={mw.automatisch_erstellen} onchange={(e) => automatisch(e.currentTarget.checked)} /><span>{t('ma.automatisch')}</span></label>
  </div>
{/if}
{#if !fall}<Refusal {error} />{/if}
<Table label={t('ein.tab.mahnungen')} columns={cols} liste="dunning_notice.list" csv="mahnungen.csv" {reload} onpage={(p) => (summe = (p.roh as { summe: string }).summe)}>
  {#snippet cell(z, c)}
    {#if c.key === 'nummer'}<a href={`${basis}/${z.rechnung_id}`}><strong>{c.value(z)}</strong></a>
    {:else if c.key === 'offen'}<span class="betrag">{c.value(z)}</span>
    {:else if c.key === 'stufe'}<span class="status" class:attn={z.stufe !== '0'}><Glosse text={c.value(z)} /></span>
    {:else}<Glosse text={c.value(z)} />{/if}
  {/snippet}
</Table>
<p class="quiet small unter">{t('ma.kommen')} <a href="#/einnahmen/rechnungen">{t('ein.tab.rechnungen')}</a></p>

{#if id === 'einstellungen'}
  <MahnEinstellungen close={basis} {trail} />
{:else if fall}
  <Sheet title={m ? t('ma.fall', { nr: m.rechnung.nummer ?? '' }) : t('ma.titel')} sub={m ? `${m.rechnung.kunde} · ${t(`ma.z.${m.zustand}` as Key)}` : undefined} close={basis} {trail}>
    {#if m}
      <p class="hero-betrag" data-testid="fall-summe">{geld(gesamt)}</p>
      <p><a href={'#/einnahmen/rechnungen/' + m.rechnung.rechnung_id}>{t('ma.zur_rechnung')}</a></p>
      <dl class="kv">
        <div><dt>{t('ma.offen')}</dt><dd class="betrag" data-testid="fall-offen">{geld(m.offen)}</dd></div>
        <div><dt>{t('re.faellig')}</dt><dd>{datum(m.rechnung.faellig_am)}</dd></div>
        <div><dt>{t('ma.stufe')}</dt><dd>{m.stufe ? t('ma.stufe.n', { n: m.stufe }) : t('ma.stufe.keine')}</dd></div>
        <div><dt>{t('ma.gebuehren')}</dt><dd class="betrag">{geld(m.gebuehren)}</dd></div>
        <div><dt>{t('ma.zinsen')}</dt><dd class="betrag">{m.zinsen.betrag != null ? geld(m.zinsen.betrag) : '–'}</dd></div>
        {#if m.verzug}<div><dt>{t('ma.verzug')}</dt><dd>{t('ma.ab', { datum: datum(m.verzug.ab) })} · {t(`ma.verzug.${m.verzug.grund}` as Key)}</dd></div>{/if}
        {#if m.pauschale != null}<div><dt>{t('ma.pauschale')}</dt><dd class="betrag">{geld(m.pauschale)}</dd></div>{/if}
        {#if Number(m.kosten_offen)}<div><dt>{t('ma.kosten_offen')}</dt><dd class="betrag">{geld(m.kosten_offen)}</dd></div>{/if}
        <div><dt>{t('ma.bankdaten')}</dt><dd data-testid="bankdaten">{m.bankdaten.stand ? datum(m.bankdaten.stand) : t('ma.bankdaten.keine')}</dd></div>
        {#if m.naechste_stufe}<div><dt>{t('ma.naechste')}</dt><dd>{t('ma.stufe.n', { n: m.naechste_stufe.stufe })} · {t('ma.ab', { datum: datum(m.naechste_stufe.faellig_ab) })}</dd></div>{/if}
      </dl>
      {#if m.zinsen.hinweis && m.zinsen.betrag != null}<p class="quiet small">{m.zinsen.hinweis}</p>{/if}
      {#if m.rueckfrage}<Naechster text={m.rueckfrage.frage} action={t('ma.zur_rueckfrage')} href="#/eingang" attn />{/if}
      <Warnungen {warnungen} />
      <Refusal {error} />

      {#if m.entwurf}
        <section class="gruppe-ma" aria-labelledby="ma-vorschau">
          <h3 id="ma-vorschau">{t('ma.vorschau', { n: m.entwurf.stufe })}</h3>
          <div class="brief" data-testid="mahnung-vorschau">
            <p><strong>{m.entwurf.betreff}</strong></p>
            <p>{m.entwurf.text}</p>
            <p class="small quiet">{t('ma.offen')} {geld(m.entwurf.offen)} · {t('ma.gebuehren')} {geld(m.entwurf.gebuehr)} · {t('ma.zinsen')} {m.entwurf.zinsen.betrag != null ? geld(m.entwurf.zinsen.betrag) : '–'} · <strong>{geld(m.entwurf.summe)}</strong></p>
          </div>
          <div class="actions left">
            <button type="button" class="btn primary" onclick={() => (senden = true)}>{t('ma.senden')}</button>
            <button type="button" class="btn" onclick={() => (markieren = true)}>{t('ma.markieren')}</button>
            <button type="button" class="btn" onclick={async () => speichern(await datei(`/v1/files/${m!.entwurf!.datei.hash}`), m!.entwurf!.datei.name)}><Icon name="runterladen" size={18} />PDF</button>
            <button type="button" class="link-btn" onclick={verwerfen}>{t('ma.verwerfen')}</button>
          </div>
        </section>
      {:else if m.zustand === 'offen' && m.naechste_stufe}
        <div class="actions left"><button type="button" class="btn primary" onclick={erstellen}>{t('ma.erstellen', { n: m.naechste_stufe.stufe })}</button></div>
      {:else if m.zustand === 'alle_stufen_gesendet'}
        <p class="note">{t('ma.alle')}</p>
      {/if}
      {#if posten && ['offen', 'ausgesetzt', 'alle_stufen_gesendet'].includes(m.zustand)}
        <div class="actions left"><button type="button" class="btn" data-testid="ausfall" onclick={() => (ausfall = true)}>{t('opd.aus.do')}</button></div>
        <Forderungsausfall bind:open={ausfall} postenId={posten} betrag={m.offen} ondone={laden} />
      {/if}

      {#if m.zustand === 'offen' || m.zustand === 'ausgesetzt'}
        <section class="gruppe-ma" aria-labelledby="ma-weiteres">
          <h3 id="ma-weiteres">{t('ma.weiteres')}</h3>
          {#if m.aussetzung}
            <p class="note"><strong>{t('ma.z.ausgesetzt')}:</strong> {m.aussetzung.grund} <button type="button" class="link-btn" onclick={fortsetzen}>{t('ma.fortsetzen')}</button></p>
          {:else}
            <form class="aussetzen" onsubmit={aussetzen}>
              <label class="field"><span>{t('ma.grund')}</span><input bind:value={grund} autocomplete="off" placeholder={t('ma.grund.beispiel')} /></label>
              <button type="submit" class="btn">{t('ma.aussetzen')}</button>
            </form>
          {/if}
          {#if posten}<a class="btn" href={'#/auswertungen/offene-posten/' + posten}>{t('op.erfassen')}</a>{/if}
        </section>
      {/if}

      <section class="gruppe-ma" aria-labelledby="ma-verlauf">
        <h3 id="ma-verlauf">{t('ma.verlauf')}</h3>
        <ul class="rows" data-testid="verlauf">
          {#each m.mahnungen as x (x.mahnung_id)}
            <li class="row static hist">
              <span><strong>{t('ma.stufe.n', { n: x.stufe })}</strong> · {t(`ma.mz.${x.zustand}` as Key)}{x.zustellung ? ` · ${t(`re.weg.${x.zustellung.weg}` as Key)} · ${t(`re.zustellung.${x.zustellung.zustand}` as Key)}` : ''} · {wer(x.erstellt_von)}</span>
              <span>{datum(x.gesendet_am ?? x.erstellt_am)}</span>
            </li>
          {:else}
            <li class="quiet">{t('ma.keine')}</li>
          {/each}
        </ul>
      </section>
    {:else}
      <Refusal {error} />
    {/if}
  </Sheet>

  <Confirm bind:open={senden} title={t('ma.frage', { n: m?.entwurf?.stufe ?? '' })} action={t('ma.senden')} onconfirm={ersteFrage}>
    <p>{t('ma.frage.an', { kunde: m?.rechnung.kunde ?? '' })}</p>
  </Confirm>
  <Confirm bind:open={zweite} title={t('ma.frage.alt')} action={t('ma.trotzdem')} onconfirm={() => sendenJetzt(true)}>
    <p data-testid="bankdaten-alt">{m?.bankdaten.stand ? t('ma.frage.alt.text', { datum: datum(m.bankdaten.stand), faellig: datum(m.rechnung.faellig_am) }) : t('ma.frage.alt.keine', { faellig: datum(m?.rechnung.faellig_am) })}</p>
  </Confirm>
  <Confirm bind:open={markieren} title={t('ma.markieren')} action={t('ma.markieren')} onconfirm={markierenJetzt}>
    <label class="field"><span>{t('re.markieren.datum')}</span><input type="date" bind:value={mk.datum} max={heute()} required /></label>
    <label class="field"><span>{t('re.markieren.weg')}</span><select bind:value={mk.weg}>{#each WEGE as w (w)}<option value={w}>{t(`re.weg.${w}` as Key)}</option>{/each}</select></label>
  </Confirm>
{/if}

<style>
  .stufen {
    display: flex;
    flex-wrap: wrap;
    gap: var(--s1) var(--s5);
    padding: 0;
    margin: 0 0 var(--s3);
    list-style: none;
    font-size: var(--fs-sm);
  }
  .auto {
    margin: 0 0 var(--s4);
    padding: var(--s3) var(--s4);
    background: var(--chrome);
    border-radius: var(--r);
  }
  .gruppe-ma {
    margin-top: var(--s5);
  }
  .aussetzen {
    display: flex;
    align-items: flex-end;
    gap: var(--s2);
    flex-wrap: wrap;
  }
  .aussetzen .field {
    flex: 1;
    min-width: 200px;
    margin-bottom: 0;
  }
  .hist {
    grid-template-columns: minmax(0, 1fr) auto;
  }
</style>
