<script lang="ts">
  // Schnittstellen > Agent verbinden: what an agent needs, in order, with what is already there
  // (company, second factor, key) and the MCP configuration. The key itself shows only in the sheet.
  import { app } from '../lib/app.svelte'
  import { liste } from '../lib/liste'
  import { t } from '../lib/i18n.svelte'
  import { seg } from '../lib/router.svelte'
  import { mcpConfig } from '../lib/mcp'
  import { toast } from '../lib/toast.svelte'
  import Glosse from '../lib/Glosse.svelte'
  import SchluesselNeu from './SchluesselNeu.svelte'
  import type { Schluessel } from './Schluessel.svelte'

  const basis = '#/konto/automatisierung/schnittstellen/agent'
  let keys = $state<Schluessel[]>([])
  const laden = () => app.mandant && liste<Schluessel>('api_key.list', { pro: 500, filter: { status: 'aktiv' } }).then((r) => (keys = r.rows.filter((k) => !k.app)), () => {})
  laden()
  const config = $derived(mcpConfig())
  const kopieren = async () => {
    await navigator.clipboard.writeText(config)
    toast(t('toast.kopiert'))
  }
</script>

{#snippet stand(da: string)}<span class="row-value"><span class="status" class:an={da} class:attn={!da}>{da || t('agent.fehlt')}</span></span>{/snippet}

<p class="lead">{t('agent.lead')}</p>
<p class="quiet"><Glosse text={t('schluessel.nie')} /></p>
<ol class="rows" aria-label={t('schnittstellen.tab.agent')}>
  <li class="row static">
    <span class="row-label">1. {t('agent.unternehmen')}</span>
    {@render stand(app.mandant?.display_name ?? '')}
    {#if !app.mandant}<a class="btn" href="#/start">{t('agent.unternehmen.anlegen')}</a>{/if}
  </li>
  <li class="row static">
    <span class="row-label">2. {t('faktor.titel')}</span>
    {@render stand(app.account?.zweiter_faktor_aktiv ? t('agent.aktiv') : '')}
    {#if !app.account?.zweiter_faktor_aktiv}<a class="btn" href="#/konto/du/sicherheit">{t('faktor.einrichten')}</a>{/if}
  </li>
  <li class="row static">
    <span class="row-label">3. {t('schluessel.titel')}</span>
    {@render stand(keys.map((k) => k.name).join(', '))}
    {#if app.mandant}<a class="btn" class:primary={!keys.length} href={basis + '/neu'}>{t('schluessel.neu')}</a>{/if}
  </li>
</ol>
<h3 class="list-head">4. {t('agent.config')}</h3>
<p class="quiet">{t('agent.config.text')}</p>
<div class="secret"><code class="config">{config}</code><button type="button" class="btn" onclick={kopieren}>{t('aktion.kopieren')}<span class="sr"> {t('agent.config')}</span></button></div>
<p class="quiet">{t(app.links.mcp === 'oauth' ? 'agent.ohne_schluessel' : 'agent.weitere')} <a href="#/konto/automatisierung/schnittstellen/cli">{t('schnittstellen.tab.cli')}</a></p>

{#if seg()[4] === 'neu' && app.mandant}
  <SchluesselNeu close={basis} zurueck={t('schnittstellen.tab.agent')} onneu={laden} />
{/if}

<style>
  .config {
    flex: 1 1 24ch;
    white-space: pre-wrap;
  }
  .list-head + p {
    margin-top: var(--s3);
  }
  @media (min-width: 761px) {
    .row {
      grid-template-columns: minmax(0, 2fr) minmax(0, 3fr) 200px;
    }
    .row > .btn {
      justify-self: end;
    }
  }
  .secret {
    align-items: flex-start;
    margin: var(--s3) 0 var(--s4);
  }
</style>
