<script lang="ts">
  // Konto > Automatisierung > Schnittstellen: tabs for the API-Schlüssel, the guided
  // page that connects an agent, the webhooks (outbound and
  // the inbound address), the Ereignisse with their deliveries, how to connect CLI and MCP, and
  // Bankkonto (D-426): the ways bank data arrives, the Bankzugänge, the Bankkonten and the CSV Zuordnungsprofile.
  // Technical lists: no export menu.
  import { reiter } from '../lib/reiter'
  import { t, datum } from '../lib/i18n.svelte'
  import { seg } from '../lib/router.svelte'
  import type { Key } from '../lib/strings'
  import { tip } from '../lib/tip'
  import { toast } from '../lib/toast.svelte'
  import { app } from '../lib/app.svelte'
  import { begriff } from '../lib/begriff'
  import Table, { type Col } from '../lib/Table.svelte'
  import Schluessel from './Schluessel.svelte'
  import Agent from './Agent.svelte'
  import Webhooks from './Webhooks.svelte'
  import Bank from './Bank.svelte'
  import BankWahl from './BankWahl.svelte'
  import Doppelt from './Doppelt.svelte'
  import Profile from './Profile.svelte'
  import KeinMandant from '../lib/KeinMandant.svelte'
  import { startbar } from '../lib/bankzugang'
  import { verwaltet } from '../lib/app.svelte'
  import { query, type Schemas } from '../lib/api'

  const s = $derived(seg())
  const TABS = ['schluessel', 'agent', 'webhooks', 'ereignisse', 'cli', 'bankkonto']
  const tab = $derived(TABS.includes(s[3]) ? s[3] : 'schluessel')
  const STATUS = ['zugestellt', 'fehlgeschlagen', 'offen', 'ohne_webhook']
  const cols: Col<Schemas['Ereigniszeile']>[] = [
    { key: 'type', label: t('ereignis.typ'), value: (e) => e.type, options: [] },
    { key: 'at', label: t('ereignis.zeit'), sort: true, date: true, value: (e) => datum(e.at, true) },
    { key: 'status', label: t('ereignis.status'), options: STATUS.map((x) => [x, t(`ereignis.status.${x}` as Key)]), value: (e) => t(`ereignis.status.${e.status}` as Key) },
    { key: 'seq', label: t('ereignis.nr'), sort: true, value: (e) => String(e.seq) },
  ]
  let anzahl = $state<number | null>(null)
  let typen = $state<[string, string][]>([])
  query('event.types', {}).then((x) => (typen = x.map((y) => [y.type, y.type])), () => {})
  const ereignisCols = $derived(cols.map((c) => (c.key === 'type' ? { ...c, options: typen } : c)))
  const befehle = $derived([
    ['CLI', `decuma login --url ${location.origin} --email ${app.account?.email ?? ''}`],
    ['MCP', `claude mcp add decuma --env DECUMA_URL=${location.origin} --env DECUMA_API_KEY=<API-Schlüssel> -- decuma mcp`],
    // The remote endpoint, when the installation offers it (DECUMA_MCP).
    ...(app.links.mcp === 'oauth' ? [[t('cli.remote'), `${location.origin}/mcp`]] : []),
    ...(app.links.mcp && app.links.mcp !== 'aus' ? [[t('cli.remote_schluessel'), `claude mcp add --transport http decuma ${location.origin}/mcp --header "Authorization: Bearer <API-Schlüssel>"`]] : []),
  ])
  const kopieren = async (x: string) => {
    await navigator.clipboard.writeText(x).catch(() => {})
    toast(t('toast.kopiert'))
  }
</script>

<h2 class="section-title">{t('schnittstellen.titel')}</h2>
<nav class="tabs sub" use:reiter aria-label={t('schnittstellen.titel')}>
  {#each TABS as k (k)}<a href={`#/konto/automatisierung/schnittstellen/${k}`} aria-current={tab === k ? 'page' : undefined} use:tip={t(`schnittstellen.tab.${k}.tip` as Key)}>{t(`schnittstellen.tab.${k}` as Key)}</a>{/each}
</nav>
{#if tab === 'bankkonto'}
  {#if app.mandant}
    <!-- The picker and the duplicate check open over this tab: closing them shows it freshly loaded (a new Bankzugang and its Bankkonten). -->
    {#key s[4]}<Bank />{/key}
    <Profile />
    {#if s[4] === 'verbinden' && startbar()}<BankWahl />{:else if s[4] === 'doppelt' && verwaltet()}<Doppelt id={s[5]} />{/if}
  {:else}
    <KeinMandant />
  {/if}
{:else if tab === 'agent'}
  <Agent />
{:else if tab === 'webhooks'}
  <Webhooks />
{:else if tab === 'ereignisse'}
  <p class="lead">{t('ereignis.lead')}</p>
  <Table label={t('schnittstellen.tab.ereignisse')} columns={ereignisCols} liste="event.list" onpage={(p) => (anzahl = p.gefiltert)} />
  {#if anzahl === 0}<p class="quiet">{t('ereignis.leer')}</p>{/if}
{:else if tab === 'cli'}
  <p class="lead">{t('cli.lead')}</p>
  <ul class="rows">
    {#each befehle as [was, cmd] (was)}
      <li class="row static"><span class="row-label">{was}</span><code class="row-value mono">{cmd}</code><button type="button" class="btn" onclick={() => kopieren(cmd)}>{t('aktion.kopieren')}<span class="sr"> {was}</span></button></li>
    {/each}
  </ul>
  {#if app.links.mcp === 'oauth'}<p class="quiet">{t(begriff() === 'mandant' ? 'cli.remote.text' : 'cli.remote.text.einer')}</p>{/if}
  <p class="quiet">{t('cli.schluessel')} <a href="#/konto/automatisierung/schnittstellen/schluessel">{t('schluessel.titel')}</a></p>
{:else}
  <Schluessel />
{/if}
