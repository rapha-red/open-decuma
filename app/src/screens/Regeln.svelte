<script lang="ts">
  // Konto > Automatisierung > Regeln: the list, the detail of a Regel (pause, its Rücknahmen,
  // "Regel erneut anwenden") and the sheet of the Rücknahme (Work 1b, processes 6a). An active Regel
  // offers only "Pausieren"; a paused one the Rücknahme, after its preview.
  import { command, query, type QueryResult } from '../lib/api'
  import { t, datum } from '../lib/i18n.svelte'
  import { seg } from '../lib/router.svelte'
  import { geld } from '../lib/buch'
  import { toast } from '../lib/toast.svelte'
  import Refusal from '../lib/Refusal.svelte'
  import Empty from '../lib/Empty.svelte'
  import Ruecknahme from './Ruecknahme.svelte'

  type Regel = QueryResult<'regel.lesen'>
  const basis = '#/konto/automatisierung/regeln'
  const s = $derived(seg())
  let regeln = $state<Regel[] | null>(null)
  let regel = $state<Regel | null>(null)
  let vorschau = $state<QueryResult<'regel.ruecknahme_vorschau'> | null>(null)
  let rn = $state<QueryResult<'regel.ruecknahmen'>>([])
  let error = $state<unknown>(null)
  let busy = $state(false)
  let reload = $state(0)

  $effect(() => {
    void reload
    query('regel.liste', {}).then((l) => (regeln = l.zeilen), (e) => (error = e))
  })
  $effect(() => {
    void reload
    const id = s[3]
    if (!id) return
    query('regel.lesen', { regel_id: id }).then(async (r) => {
      regel = r
      vorschau = await query('regel.ruecknahme_vorschau', { regel_id: id })
      rn = await query('regel.ruecknahmen', { regel_id: id })
    }, (e) => (error = e))
  })
  const neu = () => reload++

  async function schalten(an: boolean) {
    if (!regel) return
    busy = true
    error = null
    try {
      await command(an ? 'regel.aktivieren' : 'regel.pausieren', { regel_id: regel.regel_id })
      neu()
    } catch (e) {
      error = e
    } finally {
      busy = false
    }
  }
  const letzte = $derived(rn[0])
  const zurueck = $derived(letzte ? letzte.vorgaenge.filter((v) => v.offen).length : 0)
  async function erneut() {
    if (!regel || !letzte) return
    busy = true
    error = null
    try {
      const r = await command('regel.erneut_anwenden', { regel_id: regel.regel_id, ruecknahme_id: letzte.ruecknahme_id })
      toast(t('rn.erneut.done', { n: r.gebucht.length }))
      neu()
    } catch (e) {
      error = e
    } finally {
      busy = false
    }
  }
</script>

{#if !s[3]}
  <h2 class="section-title">{t('auto.regeln')}</h2>
  {#if regeln?.length === 0}
    <Empty title={t('auto.regeln')} text={t('rg.leer')} />
  {:else if regeln}
    <ul class="regeln">
      {#each regeln as r (r.regel_id)}
        <li><a href={`${basis}/${r.regel_id}`}><span class="strong">{r.name}</span></a><span class="quiet">{r.satz}</span><span class="zustand">{t(r.aktiv ? 'rg.an' : 'rg.pause')}</span></li>
      {/each}
    </ul>
  {/if}
  <Refusal {error} />
{:else if regel}
  <p><a href={basis}>{t('rg.zurueck')}</a></p>
  <h2 class="section-title">{regel.name}</h2>
  <p>{regel.satz}</p>
  <p class="zustand">{t(regel.aktiv ? 'rg.an' : 'rg.pause')}</p>
  {#if letzte}
    <p class="note">{t('rn.stand', { datum: datum(letzte.am), n: letzte.anzahl, betrag: geld(letzte.brutto) })} {#if letzte.uebersprungen.length}{t('rn.offen', { n: letzte.uebersprungen.length })}{/if}</p>
    {#if zurueck}
      <p class="actions">
        <button class="btn" disabled={!regel.aktiv || busy} onclick={erneut}>{t('rn.erneut')}</button>
        <span class="quiet">{t(regel.aktiv ? 'rn.erneut.l' : 'rn.erneut.pause', { n: zurueck })}</span>
      </p>
    {/if}
  {/if}
  {#if regel.aktiv}
    <p class="actions"><button class="btn" disabled={busy} onclick={() => schalten(false)}>{t('rn.pausieren')}</button><span class="quiet">{t('rn.pausieren.l')}</span></p>
  {:else}
    <p class="actions">
      <button class="btn" disabled={busy} onclick={() => schalten(true)}>{t('rn.fortsetzen')}</button>
      {#if vorschau?.anzahl}<a class="btn" href={`${basis}/${regel.regel_id}/ruecknahme`}>{t('rn.do')}</a><span class="quiet">{t('rn.do.l')}</span>{/if}
    </p>
    {#if vorschau && !vorschau.anzahl}<p class="quiet">{t('rn.nichts')}</p>{/if}
  {/if}
  <Refusal {error} />
  {#if s[4] === 'ruecknahme' && vorschau}
    <Ruecknahme {regel} {vorschau} close={`${basis}/${regel.regel_id}`} fertig={neu} />
  {/if}
{/if}

<style>
  .regeln {
    list-style: none;
    padding: 0;
    display: grid;
    gap: var(--s3, 12px);
  }
  .regeln li {
    display: grid;
    gap: 2px;
  }
  .actions {
    display: flex;
    flex-wrap: wrap;
    gap: var(--s3, 12px);
    align-items: center;
  }
</style>
