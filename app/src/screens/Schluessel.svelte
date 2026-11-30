<script lang="ts" module>
  import type { Schemas } from '../lib/api'
  export type Schluessel = Schemas['Info'] & { status: 'aktiv' | 'widerrufen' | 'abgelaufen' }
</script>

<script lang="ts">
  import Glosse from '../lib/Glosse.svelte'
  // Konto > API & Agenten > API-Schlüssel: list, create (SchluesselNeu), revoke behind the
  // confirmation dialog. An active key with every class or without an expiry is marked. A technical list: no export menu.
  import { command } from '../lib/api'
  import { app } from '../lib/app.svelte'
  import { t, datum } from '../lib/i18n.svelte'
  import { seg } from '../lib/router.svelte'
  import type { Key } from '../lib/strings'
  import { toast } from '../lib/toast.svelte'
  import Table, { type Col } from '../lib/Table.svelte'
  import Confirm from '../lib/Confirm.svelte'
  import Empty from '../lib/Empty.svelte'
  import { KLASSEN } from '../lib/Freigabeklassen.svelte'
  import SchluesselNeu from './SchluesselNeu.svelte'

  type K = Schluessel
  const basis = '#/konto/automatisierung/schnittstellen/schluessel'
  const cols: Col<K>[] = [
    { key: 'name', label: t('feld.bezeichnung'), sort: true, value: (k) => (k.app ? `${k.name} (${t('schluessel.app')})` : k.name) },
    { key: 'freigabeklassen', label: t('schluessel.darf'), tip: t('term.freigabeklasse.tip'), value: (k) => k.approval_classes.map((f) => t(`klasse.${f}` as Key)).join(', ') || t('schluessel.nur_lesen') },
    { key: 'created_at', label: t('schluessel.erstellt'), sort: true, date: true, value: (k) => datum(k.created_at) },
    { key: 'valid_until', label: t('schluessel.gueltig_bis'), sort: true, value: (k) => (k.valid_until ? datum(k.valid_until) : t('schluessel.unbegrenzt')) },
    { key: 'status', label: t('schluessel.status'), options: ['aktiv', 'widerrufen', 'abgelaufen'].map((s) => [s, t(`schluessel.status.${s}` as Key)]), value: (k) => t(`schluessel.status.${k.status}` as Key) },
  ]

  let anzahl = $state<number | null>(null)
  let reload = $state(0)

  let widerruf = $state<K | null>(null)
  let frage = $state(false)
</script>

<div class="page-head">
  <p class="lead">{t('schluessel.text')}</p>
  {#if anzahl}<a class="btn primary" href={basis + '/neu'}>{t('schluessel.neu')}</a>{/if}
</div>
<p class="quiet"><Glosse text={t('schluessel.nie')} /></p>

{#if anzahl === 0}
  <Empty title={t('schluessel.leer.titel')} text={t('schluessel.leer.text')}><a class="btn primary" href={basis + '/neu'}>{t('schluessel.neu')}</a> <a class="btn" href="#/konto/automatisierung/schnittstellen/agent">{t('schnittstellen.tab.agent')}</a></Empty>
{/if}
<div class:hidden={anzahl === 0}>
  <Table label={t('schluessel.titel')} columns={cols} liste="api_key.list" {reload} onpage={(p) => (anzahl = p.gesamt)}>
    {#snippet cell(k, c)}
      {#if c.key === 'freigabeklassen' && k.approval_classes.length}
        <ul class="klassen">{#each k.approval_classes as f (f)}<li>{t(`klasse.${f}` as Key)}</li>{/each}</ul>
        {#if k.status === 'aktiv' && KLASSEN.every((f) => k.approval_classes.includes(f))}<span class="status attn">{t('schluessel.alle_klassen')}</span>{/if}
      {:else if c.key === 'valid_until' && k.status === 'aktiv' && !k.valid_until && !k.app}<span class="status attn">{c.value(k)}</span>
      {:else}<Glosse text={c.value(k)} />{/if}
    {/snippet}
    {#snippet actions(k)}
      {#if k.status === 'aktiv'}
        <button type="button" class="btn" onclick={() => ((widerruf = k), (frage = true))}>{t('schluessel.widerrufen')}<span class="sr"> {k.name}</span></button>
      {/if}
    {/snippet}
  </Table>
</div>

{#if seg()[4] === 'neu' && app.mandant}
  <SchluesselNeu close={basis} zurueck={t('schnittstellen.titel')} onneu={() => reload++} />
{/if}

<Confirm
  bind:open={frage}
  title={t('schluessel.widerrufen.frage', { name: widerruf?.name ?? '' })}
  action={t('schluessel.widerrufen')}
  onconfirm={async () => {
    await command('api_key.revoke', { id: widerruf!.id })
    reload++
    toast(t('schluessel.widerrufen.ok'))
  }}
>
  <p>{t('schluessel.widerrufen.folge')}</p>
</Confirm>

<style>
  .klassen {
    display: flex;
    flex-wrap: wrap;
    gap: var(--s1);
    list-style: none;
    margin: 0;
    padding: 0;
  }
  .klassen > li {
    padding: 0 var(--s2);
    border: var(--hairline);
    border-radius: var(--r);
    background: var(--chrome);
    font-size: var(--fs-sm);
    white-space: nowrap;
  }
</style>
