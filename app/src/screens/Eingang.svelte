<script lang="ts">
  // Eingang: the queue of Vorgänge with state, one line, amount and the next step per row.
  // "Beleg hochladen" leads to the scanning view. A Vorgang opens as a sheet below the queue and
  // closes back to it with its filters; `neu` is the capture form, `import` the bank file import,
  // `einstellungen` the duplicates and the mapping profiles. The tab "Zahlungen" is Zahlungen.svelte.
  import Glosse from '../lib/Glosse.svelte'
  import { command, query, type Schemas } from '../lib/api'
  import { untrack } from 'svelte'
  import { t, datum } from '../lib/i18n.svelte'
  import { seg, route, href } from '../lib/router.svelte'
  import { toast } from '../lib/toast.svelte'
  import { geld, zurueck, dorthin } from '../lib/buch'
  import type { Key } from '../lib/strings'
  import Table, { type Col } from '../lib/Table.svelte'
  import Naechster from '../lib/Naechster.svelte'
  import Sheet from '../lib/Sheet.svelte'
  import Refusal from '../lib/Refusal.svelte'
  import Icon from '../lib/Icon.svelte'
  import Import from './Import.svelte'
  import Profile from './Profile.svelte'
  import Vorgang from './Vorgang.svelte'
  import Erfassen from './Erfassen.svelte'
  import Rechnungsbesitz from '../lib/Rechnungsbesitz.svelte'

  type Z = Schemas['Vorgangszeile']
  const s = $derived(seg())
  const ZUSTAENDE = ['neu', 'gelesen', 'vorgeschlagen', 'rueckfrage', 'gebucht', 'erledigt_ohne_buchung']
  const schritt = (z: Z) => (typeof z.naechster_schritt === 'string' ? z.naechster_schritt : (z.naechster_schritt as { code: string }).code)
  const cols: Col<Z>[] = [
    { key: 'zeile', label: t('eingang.was'), value: (z) => z.zeile },
    { key: 'betrag', label: t('eingang.betrag'), sort: true, num: true, value: (z) => geld(z.betrag, z.waehrung) },
    { key: 'zustand', label: t('eingang.stand'), sort: true, options: ZUSTAENDE.map((x) => [x, t(`zustand.${x}` as Key)]), value: (z) => t(`zustand.${z.zustand}` as Key) },
    { key: 'erstellt_am', label: t('eingang.eingegangen'), sort: true, date: true, value: (z) => datum(z.erstellt_am) },
  ]
  let anzahl = $state<number | null>(null)
  let reload = $state(0)
  const offen = (id: string) => href(`/eingang/${id}`, route.query)
  const schliessen = $derived(zurueck('/eingang'))
  $effect(() => {
    // Back from a sheet: the queue shows what changed there.
    if (!s[1]) untrack(() => reload++)
  })

  // Eingang > Einstellungen: the duplicates setting.
  let dubletten = $state<'ablehnen' | 'zulassen' | null>(null)
  let error = $state<unknown>(null)
  $effect(() => {
    if (s[1] === 'einstellungen') query('eingang.einstellungen', {}).then((r) => (dubletten = r.dubletten), (e) => (error = e))
  })
  async function setzen(v: 'ablehnen' | 'zulassen') {
    error = null
    try {
      dubletten = (await command('eingang.einstellungen_setzen', { dubletten: v })).dubletten
      toast(t('toast.gespeichert'))
    } catch (e) {
      error = e
    }
  }
</script>

<section class="page">
  <div class="page-head">
    <h1>{t('nav.eingang')}</h1>
    <div class="actions">
      <a class="btn" href="#/eingang/einstellungen">{t('eingang.einstellungen')}</a>
      <a class="btn" href={dorthin('/eingang/import')}>{t('import.titel')}</a>
      <a class="btn primary" href="#/startseite/scannen"><Icon name="hochladen" size={18} />{t('eingang.hochladen')}</a>
    </div>
  </div>
  {#if anzahl === 0 && !Object.keys(route.query).length}
    <Naechster text={t('eingang.leer')} action={t('eingang.hochladen')} href="#/startseite/scannen" />
  {/if}
  <Rechnungsbesitz {reload} geaendert={() => reload++} />
  <Table label={t('nav.eingang')} columns={cols} liste="eingang.liste" csv="eingang.csv" {reload} onpage={(p) => (anzahl = p.gesamt)}>
    {#snippet cell(z, c)}
      {#if c.key === 'zeile'}<a href={offen(z.vorgang_id)}>{z.zeile}</a>
      {:else if c.key === 'betrag'}<span class="betrag">{c.value(z)}</span>
      {:else if c.key === 'zustand'}<span class="status" class:attn={z.zustand === 'rueckfrage'} class:an={z.zustand === 'vorgeschlagen' || z.zustand === 'gelesen'}><Glosse text={c.value(z)} /></span>
      {:else}{c.value(z)}{/if}
    {/snippet}
    {#snippet actions(z)}
      {#if schritt(z) !== 'keiner'}<a class="btn" href={offen(z.vorgang_id)}>{t(`schritt.${schritt(z)}` as Key)}<span class="sr"> {z.zeile}</span></a>{/if}
    {/snippet}
  </Table>
</section>

{#if s[1] === 'einstellungen'}
  <Sheet title={t('eingang.einstellungen')} close="#/eingang" trail={[[t('nav.eingang'), '#/eingang']]}>
    <fieldset class="choice">
      <legend>{t('dubletten.frage')}</legend>
      {#each ['ablehnen', 'zulassen'] as const as d (d)}
        <label class="option" class:on={dubletten === d}>
          <input type="radio" name="dubletten" value={d} checked={dubletten === d} onchange={() => setzen(d)} />
          <span><span class="option-label">{t(`dubletten.${d}`)}</span><span class="quiet">{t(`dubletten.${d}.zeile`)}</span></span>
        </label>
      {/each}
      <p class="quiet">{t('dubletten.gilt')}</p>
    </fieldset>
    <Refusal {error} />
    <Profile />
  </Sheet>
{:else if s[1] === 'import'}
  <Import />
{:else if s[1] === 'neu'}
  {#key route.query.beleg}<Erfassen />{/key}
{:else if s[1]}
  {#key s[1]}<Vorgang vorgangId={s[1]} close={schliessen} trail={[[t('nav.eingang'), schliessen]]} />{/key}
{/if}

<style>
  /* One width for the row actions, so the column reads as a column. */
  section :global(td .btn) {
    min-width: 6.5rem;
    text-align: center;
  }
</style>
