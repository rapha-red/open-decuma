<script lang="ts">
  // The legal texts whose current version waits for the person's acceptance (R1-04): a new version,
  // or the AV-Vertrag once the Account holds a business Mandant. Until then the server refuses
  // Commands on a Mandant; reading, exporting and deleting stay.
  import { command } from '../lib/api'
  import { app, laden, abgemeldet } from '../lib/app.svelte'
  import { t } from '../lib/i18n.svelte'
  import { go } from '../lib/router.svelte'
  import Refusal from '../lib/Refusal.svelte'

  const offen = $derived(app.account?.rechtstexte_offen ?? [])
  const akz = $derived(offen.filter((x) => x.kind !== 'datenschutz').map((x) => t(`rt.akk.${x.kind}` as 'rt.akk.agb')).join(t('rt.und')))
  const ds = $derived(offen.some((x) => x.kind === 'datenschutz'))
  const satz = $derived(akz && ds ? t('rt.check.beides', { a: akz }) : akz ? t('rt.check.akz', { a: akz }) : t('rt.check.ds'))
  let ok = $state(false)
  let busy = $state(false)
  let error = $state<unknown>(null)

  async function annehmen(e: SubmitEvent) {
    e.preventDefault()
    busy = true
    error = null
    try {
      await command('account.accept_legal_texts', { texts: offen.map(({ kind, version }) => ({ kind, version })) })
      await laden()
    } catch (err) {
      error = err
    } finally {
      busy = false
    }
  }
  async function abmelden() {
    await command('session.sign_out', {}).catch(() => {})
    abgemeldet()
    go('/anmelden')
  }
</script>

<main class="rechtstexte">
  <h1>{t('rt.titel')}</h1>
  <p>{t('rt.line')}</p>
  <ul class="rows">
    {#each offen as x (x.kind)}
      <li class="row">
        <span class="row-label"><a href={x.link} target="_blank" rel="noopener">{t(`rt.${x.kind}` as 'rt.agb')}</a>{#if x.kind === 'avv'}<span class="quiet small"> · {t('rt.avv.tip')}</span>{/if}</span>
        <span class="row-value">{t('rt.fassung', { v: x.version })}</span>
      </li>
    {/each}
  </ul>
  <form onsubmit={annehmen}>
    <label class="check"><input type="checkbox" bind:checked={ok} required /> <span>{satz}</span></label>
    <Refusal {error} />
    <button class="btn primary" disabled={busy || !ok}>{t('rt.aktion')}</button>
  </form>
  <p><button type="button" class="btn" onclick={abmelden}>{t('rt.abmelden')}</button></p>
</main>

<style>
  .rechtstexte {
    max-width: 640px;
    margin: 0 auto;
    padding: 24px 16px;
    display: grid;
    gap: 16px;
  }
</style>
