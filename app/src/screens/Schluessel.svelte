<script lang="ts">
  // Konto > Automatisierung > Schnittstellen > API-Schlüssel: list, create (secret shown once),
  // revoke behind the confirmation dialog. A technical list: no export menu.
  import { command, type Schemas } from '../lib/api'
  import { app } from '../lib/app.svelte'
  import { t, datum } from '../lib/i18n.svelte'
  import { seg } from '../lib/router.svelte'
  import type { Key } from '../lib/strings'
  import { tip } from '../lib/tip'
  import { toast } from '../lib/toast.svelte'
  import Sheet from '../lib/Sheet.svelte'
  import Table, { type Col } from '../lib/Table.svelte'
  import Confirm from '../lib/Confirm.svelte'
  import Refusal from '../lib/Refusal.svelte'
  import Empty from '../lib/Empty.svelte'
  import Term from '../lib/Term.svelte'

  type K = Schemas['Info'] & { status: 'aktiv' | 'widerrufen' | 'abgelaufen' }
  const basis = '#/konto/automatisierung/schnittstellen/schluessel'
  const KLASSEN: Schemas['Freigabeklasse'][] = ['ledger_write', 'money', 'external_communication', 'filing']
  const cols: Col<K>[] = [
    { key: 'bezeichnung', label: t('feld.bezeichnung'), sort: true, value: (k) => k.bezeichnung },
    { key: 'freigabeklassen', label: t('schluessel.darf'), tip: t('term.freigabeklasse.tip'), value: (k) => k.freigabeklassen.map((f) => t(`klasse.${f}` as Key)).join(', ') || t('schluessel.nur_lesen') },
    { key: 'erstellt_am', label: t('schluessel.erstellt'), sort: true, date: true, value: (k) => datum(k.erstellt_am) },
    { key: 'gueltig_bis', label: t('schluessel.gueltig_bis'), sort: true, value: (k) => (k.gueltig_bis ? datum(k.gueltig_bis) : t('schluessel.unbegrenzt')) },
    { key: 'status', label: t('schluessel.status'), options: ['aktiv', 'widerrufen', 'abgelaufen'].map((s) => [s, t(`schluessel.status.${s}` as Key)]), value: (k) => t(`schluessel.status.${k.status}` as Key) },
  ]

  let anzahl = $state<number | null>(null)
  let reload = $state(0)

  let name = $state('')
  let klassen = $state<Schemas['Freigabeklasse'][]>([])
  let bis = $state('')
  let geheim = $state<string | null>(null)
  let error = $state<unknown>(null)
  let busy = $state(false)
  let widerruf = $state<K | null>(null)
  let frage = $state(false)

  // The secret is shown once: leaving the sheet forgets it and the form.
  $effect(() => {
    if (seg()[4] !== 'neu') {
      geheim = null
      name = ''
      klassen = []
      bis = ''
      error = null
    }
  })

  async function anlegen(e: SubmitEvent) {
    e.preventDefault()
    busy = true
    error = null
    try {
      const r = await command('api_schluessel.anlegen', { bezeichnung: name.trim(), freigabeklassen: klassen, gueltig_bis: bis ? new Date(bis + 'T23:59:59').toISOString() : null })
      geheim = r.token
      reload++
    } catch (err) {
      error = err
    } finally {
      busy = false
    }
  }
  const kopieren = async () => {
    await navigator.clipboard.writeText(geheim ?? '')
    toast(t('toast.kopiert'))
  }
</script>

<h2 class="section-title">{t('schnittstellen.titel')}</h2>
<nav class="tabs sub" aria-label={t('schnittstellen.titel')}>
  <a href={basis} aria-current="page">{t('schluessel.titel')}</a>
</nav>
<p class="lead">{t('schluessel.text.1')}<Term k="term.mandant" />{t('schluessel.text.2')}</p>
<p class="quiet">{t('schluessel.nie')}</p>

{#if anzahl === 0}
  <Empty title={t('schluessel.leer.titel')} text={t('schluessel.leer.text')}><a class="btn primary" href={basis + '/neu'}>{t('schluessel.neu')}</a></Empty>
{/if}
<div class:hidden={anzahl === 0}>
  <Table label={t('schluessel.titel')} columns={cols} liste="api_schluessel.liste" {reload} onpage={(p) => (anzahl = p.gesamt)}>
    {#snippet actions(k)}
      {#if k.status === 'aktiv'}
        <button type="button" class="btn" onclick={() => ((widerruf = k), (frage = true))}>{t('schluessel.widerrufen')}<span class="sr"> {k.bezeichnung}</span></button>
      {/if}
    {/snippet}
  </Table>
  <p><a class="btn primary" href={basis + '/neu'}>{t('schluessel.neu')}</a></p>
</div>

{#if seg()[4] === 'neu' && app.mandant}
  <Sheet title={t('schluessel.neu')} close={basis} trail={[[t('konto.titel'), '#/konto/automatisierung'], [t('schluessel.titel'), basis]]}>
    {#if geheim}
      <p>{t('schluessel.geheim.text')}</p>
      <div class="secret"><code data-testid="geheimnis">{geheim}</code><button type="button" class="btn" onclick={kopieren}>{t('aktion.kopieren')}</button></div>
    {:else}
      <form id="schluessel-form" onsubmit={anlegen}>
        <div class="field"><label for="k-name">{t('feld.bezeichnung')}</label><input id="k-name" bind:value={name} required autocomplete="off" /></div>
        <fieldset>
          <legend use:tip={t('term.freigabeklasse.tip')}>{t('schluessel.darf')}</legend>
          <p class="quiet">{t('schluessel.lesen_immer')}</p>
          {#each KLASSEN as k (k)}
            <label class="check"><input type="checkbox" value={k} bind:group={klassen} /><span use:tip={t(`klasse.${k}.tip` as Key)}>{t(`klasse.${k}` as Key)}</span></label>
          {/each}
        </fieldset>
        <div class="field"><label for="k-bis">{t('schluessel.gueltig_bis')}</label><input id="k-bis" type="date" bind:value={bis} /><span class="quiet">{t('schluessel.bis.hinweis')}</span></div>
        <Refusal {error} />
      </form>
    {/if}
    {#snippet foot()}
      {#if geheim}<a class="btn primary" href={basis}>{t('aktion.fertig')}</a>
      {:else}<a class="btn" href={basis}>{t('aktion.abbrechen')}</a><button class="btn primary" form="schluessel-form" disabled={busy}>{t('schluessel.erstellen')}</button>{/if}
    {/snippet}
  </Sheet>
{/if}

<Confirm
  bind:open={frage}
  title={t('schluessel.widerrufen.frage', { name: widerruf?.bezeichnung ?? '' })}
  action={t('schluessel.widerrufen')}
  onconfirm={async () => {
    await command('api_schluessel.widerrufen', { id: widerruf!.id })
    reload++
    toast(t('schluessel.widerrufen.ok'))
  }}
>
  <p>{t('schluessel.widerrufen.folge')}</p>
</Confirm>
