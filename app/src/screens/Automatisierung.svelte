<script lang="ts">
  import Glosse from '../lib/Glosse.svelte'
  // Konto > Automatisierung: the Regeln of the Mandant as sentences, the Freigaberichtlinie they act
  // within, and the Schnittstellen for programs. A Regel opens its detail sheet (editor, test run,
  // pause, what it did); the Freigaberichtlinie is a sheet; the Schnittstellen are a page with tabs.
  import { command, query, type Schemas } from '../lib/api'
  import { t, datum } from '../lib/i18n.svelte'
  import { seg, go } from '../lib/router.svelte'
  import type { Key } from '../lib/strings'
  import { tip } from '../lib/tip'
  import { toast } from '../lib/toast.svelte'
  import Table, { type Col } from '../lib/Table.svelte'
  import Icon from '../lib/Icon.svelte'
  import Refusal from '../lib/Refusal.svelte'
  import Warnungen from '../lib/Warnungen.svelte'
  import Regel from './Regel.svelte'
  import Freigaberichtlinie from './Freigaberichtlinie.svelte'
  import AntwortenAussteller from './AntwortenAussteller.svelte'
  import AutoBuchen from './AutoBuchen.svelte'
  import Schnittstellen from './Schnittstellen.svelte'

  type R = Schemas['Automatisierungsregel']
  const s = $derived(seg())
  const basis = '#/konto/automatisierung'
  const cols: Col<R>[] = [
    { key: 'satz', label: t('regel.satz'), main: true, value: (r) => r.satz },
    { key: 'name', label: t('regel.name'), sort: true, value: (r) => r.name },
    { key: 'kind', label: t('regel.art'), tip: t('regel.art.tip'), options: ['kontierungsregel', 'automatisierung', 'webhook_aktion'].map((a) => [a, t(`regel.art.${a}` as Key)]), value: (r) => t(`regel.art.${r.kind}` as Key) },
    { key: 'active', label: t('regel.zustand'), options: [['true', t('regel.an')], ['false', t('rule.paused')]], value: (r) => (r.active ? t('regel.an') : t('rule.paused')) },
    { key: 'changed_at', label: t('regel.geaendert'), sort: true, value: (r) => datum(r.changed_at) },
  ]
  let reload = $state(0)
  let error = $state<unknown>(null)
  let warnungen = $state<{ code: string; text: string }[]>([])

  async function schalten(r: R, an: boolean) {
    error = null
    warnungen = []
    try {
      const x = an ? await command('rule.activate', { rule_id: r.rule_id }) : await command('rule.pause', { rule_id: r.rule_id })
      warnungen = x.warnings ?? []
      toast(t(an ? 'regel.eingeschaltet' : 'regel.pausiert.ok'))
    } catch (e) {
      error = e
    }
    reload++
  }

  let vorlagen = $state<Schemas['Vorlage'][]>([])
  query('rule.templates', {}).then((v) => (vorlagen = v), () => {})
  async function ausVorlage(v: Schemas['Vorlage']) {
    error = null
    try {
      const r = await command('rule.create', { rule: v.rule })
      reload++
      go(`/konto/automatisierung/regeln/${r.rule_id}`)
    } catch (e) {
      error = e
    }
  }

  let tabelle = $state<Schemas['Tabelle'] | null>(null)
  const policyNeu = () => query('approval_policy.table', {}).then((x) => (tabelle = x), () => {})
  policyNeu()
  const allein = $derived(tabelle ? tabelle.rows.flatMap((z) => Object.values(z.cells)).filter((c) => c.entscheidung === 'darf_allein').length : 0)
  const TABS = ['schluessel', 'agent', 'webhooks', 'ereignisse', 'cli', 'bankkonto']
</script>

{#if s[2] === 'schnittstellen'}
  <Schnittstellen />
{:else}
  <h2 class="section-title" use:tip={t('regel.titel.tip')}>{t('regel.titel')}</h2>
  <p class="lead">{t('regel.lead')}</p>
  <Refusal {error} />
  <Warnungen {warnungen} />
  <Table label={t('regel.titel')} columns={cols} liste="rule.list" {reload}>
    {#snippet cell(r, c)}
      {#if c.key === 'satz'}<a href={`${basis}/regeln/${r.rule_id}`}>{r.satz}</a>
      {:else}<Glosse text={c.value(r)} />{/if}
    {/snippet}
    {#snippet actions(r)}
      <label class="switch"><input type="checkbox" role="switch" checked={r.active} onchange={(e) => schalten(r, e.currentTarget.checked)} aria-label={`${r.name}: ${t('regel.an')}`} /><span>{t(r.active ? 'regel.an' : 'rule.paused')}</span></label>
    {/snippet}
  </Table>
  <p class="actions left"><a class="btn primary" href={`${basis}/regeln/neu`}>{t('regel.neu')}</a></p>
  {#if vorlagen.length}
    <h3 class="list-head">{t('rule.templates')}</h3>
    <ul class="rows">
      {#each vorlagen as v (v.template)}
        <li class="row static"><span class="row-label">{v.rule.name}</span><span class="row-value">{v.satz}</span><button type="button" class="btn" onclick={() => ausVorlage(v)}>{t('regel.vorlage.nutzen')}<span class="sr"> {v.rule.name}</span></button></li>
      {/each}
    </ul>
  {/if}

  <AutoBuchen />

  <AntwortenAussteller />

  <h2 class="list-head">{t('fp.titel')}</h2>
  <ul class="rows">
    <li><a class="row" href={`${basis}/freigaberichtlinie`}><span class="row-label" use:tip={t('fp.tip')}>{t('fp.titel')}</span><span class="row-value">{t('fp.wert', { n: allein })}</span><Icon name="right" size={16} /></a></li>
  </ul>
  <h2 class="list-head">{t('schnittstellen.titel')}</h2>
  <ul class="rows">
    {#each TABS as k (k)}
      <li><a class="row" href={`${basis}/schnittstellen/${k}`}><span class="row-label">{t(`schnittstellen.tab.${k}` as Key)}</span><span class="row-value">{t(`schnittstellen.tab.${k}.tip` as Key)}</span><Icon name="right" size={16} /></a></li>
    {/each}
  </ul>

  {#if s[2] === 'regeln' && s[3]}
    {#key s[3]}<Regel id={s[3]} geaendert={() => reload++} />{/key}
  {:else if s[2] === 'freigaberichtlinie'}
    <Freigaberichtlinie geaendert={policyNeu} />
  {/if}
{/if}
