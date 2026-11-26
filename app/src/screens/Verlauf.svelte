<script lang="ts">
  import Glosse from '../lib/Glosse.svelte'
  // Verlauf (`#/verlauf`): the Command-Log of the Mandant. Time, Actor, what was done in one
  // sentence, the object as a link; an entry (`#/verlauf/<seq>`) opens its Begründung, its warnings
  // and, for a change of master data or Belegdaten, the old and the new value. Filters by Actor,
  // time and kind of object (`?f.objekt_id=` is "Verlauf dieses Belegs"). "Kette prüfen" runs the
  // verification query of the log.
  import { query, ohneBefehle, type Schemas } from '../lib/api'
  import { t, datum } from '../lib/i18n.svelte'
  import { seg, route, href } from '../lib/router.svelte'
  import type { Key } from '../lib/strings'
  import Table, { type Col } from '../lib/Table.svelte'
  import Sheet from '../lib/Sheet.svelte'
  import Refusal from '../lib/Refusal.svelte'
  import Crumbs from '../lib/Crumbs.svelte'
  import { tip } from '../lib/tip'

  type E = Omit<Schemas['VerlaufDetail'], 'payload' | 'result' | 'aenderung'>
  const s = $derived(seg())
  const ARTEN = ['human', 'api_schluessel', 'regel', 'agent', 'system']
  const OBJEKTE = ['buchung', 'beleg', 'vorgang', 'posten', 'bankumsatz', 'bankkonto', 'meldung', 'kostenstelle', 'api_schluessel', 'stammdaten']
  const cols: Col<E>[] = [
    { key: 'zeit', label: t('log.zeit'), sort: true, date: true, value: (e) => datum(e.zeit, true) },
    { key: 'satz', label: t('log.was'), main: true, value: (e) => e.satz },
    { key: 'actor_art', label: t('log.actor'), options: ARTEN.map((a) => [a, t(`log.actor.${a}` as Key)]), value: (e) => e.actor.name },
    { key: 'begruendung', label: t('log.begruendung.spalte'), value: (e) => e.begruendung ?? '' },
    { key: 'objekt_art', label: t('log.objekt'), options: OBJEKTE.map((o) => [o, t(`log.objekt.${o}` as Key)]), value: (e) => (e.objekt_art ? t(`log.objekt.${e.objekt_art}` as Key) : '') },
  ]
  /** The screen of an object the log names. */
  const ZIEL: Record<string, string> = { buchung: '/auswertungen/journal/', beleg: '/belege/alle/', vorgang: '/eingang/', posten: '/auswertungen/offene-posten/', meldung: '/steuern/' }
  const objektHref = (o: E['objekt']) => (o && ZIEL[o.art] ? `#${ZIEL[o.art]}${o.id}` : undefined)
  const close = $derived(href('/verlauf', route.query))
  // What a person audits: without the housekeeping of the system, unless a Wer is chosen.
  const ohneSystem = $derived(!route.query['f.actor_art'] && !route.query['f.objekt_id'])
  const fest = $derived<Record<string, string[]>>(ohneSystem ? { actor_art: ARTEN.filter((a) => a !== 'system') } : {})

  let detail = $state<Schemas['VerlaufDetail'] | null>(null)
  let error = $state<unknown>(null)
  $effect(() => {
    detail = null
    if (s[1]) query('verlauf.lesen', { seq: Number(s[1]) }).then((d) => (detail = d), (e) => (error = e))
  })
  let kette = $state<{ entries: number; fault?: unknown } | null>(null)
  const pruefen = () => query('verlauf.pruefen', {}).then((k) => (kette = k as typeof kette), (e) => (error = e))
  const wert = (v: unknown) => (v == null ? '–' : typeof v === 'object' ? JSON.stringify(v) : String(v))
</script>

<section class="page">
  <Crumbs trail={[[t('nav.startseite'), '#/startseite']]} current={t('log.title')} />
  <div class="page-head">
    <h1><span use:tip={t('log.tip')}>{t('log.title')}</span></h1>
    <button type="button" class="btn" onclick={pruefen}>{t('log.pruefen')}</button>
  </div>
  {#if kette}<p class={kette.fault ? 'note attn' : 'note'} role="status" data-testid="kette">{kette.fault ? t('log.kette.fehler', { n: kette.entries }) : t('log.kette.ok', { n: kette.entries })}</p>{/if}
  <Refusal {error} />
  {#if ohneSystem}<p class="quiet small">{t('log.ohne_system')}</p>{/if}
  <Table label={t('log.title')} columns={cols} liste="verlauf.liste" csv="verlauf.csv" {fest}>
    {#snippet cell(e, c)}
      {#if c.key === 'satz'}
        <a href={href(`/verlauf/${e.seq}`, route.query)}>{e.satz}</a>
      {:else if c.key === 'objekt_art' && objektHref(e.objekt)}
        <a href={objektHref(e.objekt)}>{c.value(e)}</a>
      {:else}<Glosse text={c.value(e)} />{/if}
    {/snippet}
  </Table>
</section>

{#if s[1] && detail}
  <Sheet title={detail.satz} sub={`${datum(detail.zeit, true)} · ${detail.actor.name}`} {close} trail={[[t('log.title'), close]]}>
    <dl class="facts">
      <div class="fact"><dt>{t('log.begruendung')}</dt><dd data-testid="begruendung">{detail.begruendung || '–'}</dd></div>
      {#if objektHref(detail.objekt)}<div class="fact"><dt>{t('log.objekt')}</dt><dd><a href={objektHref(detail.objekt)}>{t(`log.objekt.${detail.objekt!.art}` as Key)}</a></dd></div>{/if}
      {#each detail.warnungen as w}<div class="fact"><dt>{t('log.warnung')}</dt><dd>{ohneBefehle(w.text)}</dd></div>{/each}
    </dl>
    {#if detail.aenderung?.length}
      <table class="zeilen" aria-label={t('log.aenderung')}>
        <thead><tr><th scope="col">{t('log.feld')}</th><th scope="col">{t('log.alt')}</th><th scope="col">{t('log.neu')}</th></tr></thead>
        <tbody>{#each detail.aenderung as a (a.feld)}<tr><td>{a.feld}</td><td>{wert(a.alt)}</td><td>{wert(a.neu)}</td></tr>{/each}</tbody>
      </table>
    {/if}
  </Sheet>
{/if}
