<script lang="ts">
  // The sheet that creates an API-Schlüssel, below the list and below "Agent verbinden". The secret
  // lives in this component only: shown once, forgotten when the sheet closes.
  import { command, type Schemas } from '../lib/api'
  import { t } from '../lib/i18n.svelte'
  import { heute } from '../lib/mandant'
  import { mcpConfig } from '../lib/mcp'
  import { tip } from '../lib/tip'
  import { toast } from '../lib/toast.svelte'
  import Sheet from '../lib/Sheet.svelte'
  import Refusal from '../lib/Refusal.svelte'
  import Freigabeklassen, { KLASSEN } from '../lib/Freigabeklassen.svelte'

  let { close, zurueck, onneu }: { close: string; zurueck: string; onneu: () => void } = $props()

  const in90 = new Date(heute() + 'T00:00:00Z')
  in90.setUTCDate(in90.getUTCDate() + 90)

  let name = $state('')
  // What an agent that keeps the books needs; each class says below what it lets the key do.
  let klassen = $state<Schemas['Freigabeklasse'][]>(['ledger_write', 'administration'])
  let bis = $state(in90.toISOString().slice(0, 10))
  let geheim = $state<string | null>(null)
  let kopiert = $state(false)
  let error = $state<unknown>(null)
  let busy = $state(false)
  const breit = $derived([...(KLASSEN.every((k) => klassen.includes(k)) ? [t('schluessel.alle_klassen')] : []), ...(bis ? [] : [t('schluessel.unbegrenzt')])])

  async function anlegen(e: SubmitEvent) {
    e.preventDefault()
    busy = true
    error = null
    try {
      const r = await command('api_key.create', { name: name.trim(), approval_classes: klassen, valid_until: bis ? new Date(bis + 'T23:59:59').toISOString() : null })
      geheim = r.token
      onneu()
    } catch (err) {
      error = err
    } finally {
      busy = false
    }
  }
  const kopieren = async (x: string) => {
    await navigator.clipboard.writeText(x)
    if (x === geheim) kopiert = true
    toast(t('toast.kopiert'))
  }
  // The key stands in the configuration only after the person copied it.
  const config = $derived(mcpConfig((kopiert && geheim) || undefined))
</script>

<Sheet title={t('schluessel.neu')} {close} trail={[[t('konto.titel'), '#/konto/automatisierung'], [zurueck, close]]}>
  {#if geheim}
    <p>{t('schluessel.geheim.text')}</p>
    <div class="secret"><code data-testid="geheimnis">{geheim}</code><button type="button" class="btn" onclick={() => kopieren(geheim!)}>{t('aktion.kopieren')}</button></div>
    <h3>{t('agent.config')}</h3>
    <p class="quiet">{t(kopiert ? 'agent.config.mit' : 'agent.config.ohne')}</p>
    <div class="secret"><code class="config" data-testid="mcp-config">{config}</code><button type="button" class="btn" onclick={() => kopieren(config)}>{t('aktion.kopieren')}<span class="sr"> {t('agent.config')}</span></button></div>
  {:else}
    <form id="schluessel-form" onsubmit={anlegen}>
      <div class="field"><label for="k-name">{t('feld.bezeichnung')}</label><input id="k-name" bind:value={name} required autocomplete="off" /></div>
      <fieldset>
        <legend use:tip={t('term.freigabeklasse.tip')}>{t('schluessel.darf')}</legend>
        <p class="quiet">{t('schluessel.lesen_immer')}</p>
        <Freigabeklassen bind:gewaehlt={klassen} />
      </fieldset>
      <div class="field"><label for="k-bis">{t('schluessel.gueltig_bis')}</label><input id="k-bis" type="date" bind:value={bis} aria-describedby="k-bis-h" /><span class="quiet" id="k-bis-h">{t('schluessel.bis.hinweis')}</span></div>
      <div role="status">{#if breit.length}<p class="note attn" data-testid="breit">{t('schluessel.breit', { was: breit.join(', ') })}</p>{/if}</div>
      <Refusal {error} />
    </form>
  {/if}
  {#snippet foot()}
    {#if geheim}<a class="btn primary" href={close}>{t('aktion.fertig')}</a>
    {:else}<a class="btn" href={close}>{t('aktion.abbrechen')}</a><button class="btn primary" form="schluessel-form" disabled={busy}>{t('schluessel.erstellen')}</button>{/if}
  {/snippet}
</Sheet>

<style>
  .config {
    flex: 1 1 24ch;
    white-space: pre-wrap;
  }
  .secret:has(.config) {
    align-items: flex-start;
  }
  h3 {
    margin-top: var(--s5);
  }
</style>
