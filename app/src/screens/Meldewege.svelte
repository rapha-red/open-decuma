<script lang="ts">
  // Konto > Du > Benachrichtigungen: per occasion e-mail and push, the lead time of a Frist, and the
  // permission step for web push (shown before the browser asks; the states are the browser's).
  import { command, query, type Schemas } from '../lib/api'
  import { t } from '../lib/i18n.svelte'
  import { go } from '../lib/router.svelte'
  import type { Key } from '../lib/strings'
  import { tip } from '../lib/tip'
  import { toast } from '../lib/toast.svelte'
  import { pushStand, erlauben, type PushStand } from '../lib/push'
  import Sheet from '../lib/Sheet.svelte'
  import Refusal from '../lib/Refusal.svelte'

  let { close, trail }: { close: string; trail: [string, string][] } = $props()
  let e = $state<Schemas['BenachrichtigungEinstellungen'] | null>(null)
  let error = $state<unknown>(null)
  let stand = $state<PushStand>(pushStand())
  query('benachrichtigung.einstellungen', {}).then((x) => (e = x), (x) => (error = x))
  const mitPush = $derived(stand !== 'aus')

  async function speichern(ev: SubmitEvent) {
    ev.preventDefault()
    if (!e) return
    error = null
    try {
      e = await command('benachrichtigung.einstellungen_setzen', { anlaesse: e.anlaesse, frist_vorlauf_tage: e.frist_vorlauf_tage })
      toast(t('toast.gespeichert'))
      go(close)
    } catch (x) {
      error = x
    }
  }
  async function push() {
    error = null
    try {
      stand = await erlauben()
    } catch (x) {
      error = x
      stand = pushStand()
    }
  }
</script>

<Sheet title={t('du.benachrichtigungen')} {close} {trail} wide>
  {#if mitPush}
    <section aria-labelledby="pu-t">
      <h3 id="pu-t">{t('pu.titel')} <span class="status" class:an={stand === 'erlaubt'} class:attn={stand === 'abgelehnt'}>{t(`pu.stand.${stand}` as Key)}</span></h3>
      {#if stand === 'offen'}
        <p>{t('pu.was')}</p>
        <p class="actions left"><button type="button" class="btn primary" onclick={push}>{t('pu.erlauben')}</button><span class="quiet">{t('pu.danach')}</span></p>
      {:else}
        <p class:note={stand !== 'erlaubt'}>{t(`pu.zeile.${stand}` as Key)}</p>
      {/if}
    </section>
  {/if}
  <Refusal {error} />
  {#if e}
    <form id="kn-form" onsubmit={speichern}>
      <table aria-label={t('du.benachrichtigungen')}>
        <thead><tr><th scope="col">{t('kn.wann')}</th><th scope="col">{t('kn.email')}</th>{#if mitPush}<th scope="col">{t('kn.push')}</th>{/if}</tr></thead>
        <tbody>
          {#each e.anlaesse as a (a.anlass)}
            <tr>
              <th scope="row"><span use:tip={t(`nt.anlass.${a.anlass}.tip` as Key)}>{t(`nt.anlass.${a.anlass}` as Key)}</span></th>
              <td><label class="switch"><input type="checkbox" role="switch" bind:checked={a.email} aria-label={`${t(`nt.anlass.${a.anlass}` as Key)}: ${t('kn.email')}`} /></label></td>
              {#if mitPush}<td><label class="switch"><input type="checkbox" role="switch" bind:checked={a.push} disabled={stand !== 'erlaubt'} aria-label={`${t(`nt.anlass.${a.anlass}` as Key)}: ${t('kn.push')}`} /></label></td>{/if}
            </tr>
          {/each}
        </tbody>
      </table>
      <div class="field"><label for="kn-tage">{t('kn.vorlauf')}</label><input id="kn-tage" type="number" min="1" max="60" bind:value={e.frist_vorlauf_tage} /></div>
      <p class="quiet">{t('kn.fuss')} <a href="#/benachrichtigungen">{t('nt.titel')}</a></p>
    </form>
  {/if}
  {#snippet foot()}<a class="btn" href={close}>{t('aktion.abbrechen')}</a><button class="btn primary" form="kn-form">{t('aktion.speichern')}</button>{/snippet}
</Sheet>
