<script lang="ts">
  // The Bankzugänge of the Mandant (#42, ADR 0058): per Bankzugang its status (Aktiv with last and
  // next fetch, Läuft ab am, Abgelaufen with "Neu verbinden", Fehler with one line and the next
  // step), "Jetzt abrufen" (the instance refuses a second read within 5 minutes and says how long to
  // wait) and "Trennen" with a confirmation. `kompakt`: one line each above a Bankumsatz table or in
  // a Bankkonto, or the call to action "Bank verbinden" while nothing is connected. `konten` shows only
  // the Bankzugang that reads one of these Bankkonten; `leer`: no Bankumsatz yet, the call to action says so.
  import { command, query } from './api'
  import { verwaltet } from './app.svelte'
  import { t } from './i18n.svelte'
  import { href } from './router.svelte'
  import { toast } from './toast.svelte'
  import { sichtbar, stand, standText, zeile, ergebnis, startbar, type Zugang } from './bankzugang'
  import Confirm from './Confirm.svelte'
  import Refusal from './Refusal.svelte'

  let { kompakt = false, konten, leer = false, geaendert }: { kompakt?: boolean; konten?: string[]; leer?: boolean; geaendert?: () => void } = $props()

  let liste = $state<Zugang[] | null>(null)
  let error = $state<unknown>(null)
  let busy = $state('')
  // Above a table or in a Bankkonto a refused list (no right to manage) shows nothing, not a refusal.
  const laden = () => query('bank_connection.list', {}).then((l) => (liste = sichtbar(l)), (e) => (kompakt ? (liste = []) : (error = e)))
  laden()
  const gezeigt = $derived((liste ?? []).filter((z) => !konten || z.bank_accounts.some((k) => konten.includes(k.bank_account_id))))

  /** The picker over the screen this was opened from, which it closes back to. */
  const verbinden = (renews?: string) => href('/konto/automatisierung/schnittstellen/bankkonto/verbinden', { renews, von: location.hash.slice(1) })

  async function abrufen(z: Zugang) {
    busy = z.bank_connection_id
    error = null
    try {
      const r = await command('bank_connection.sync', { id: z.bank_connection_id })
      toast(t('bzg.abruf.ok', { erg: ergebnis(r.accounts) }))
      geaendert?.()
    } catch (e) {
      error = e
    } finally {
      busy = ''
      await laden()
    }
  }

  let trennen = $state<Zugang | null>(null)
  let frage = $state(false)
  async function getrennt() {
    const z = trennen!
    await command('bank_connection.revoke', { id: z.bank_connection_id })
    toast(t('bzg.trennen.ok', { bank: z.aspsp_name }))
    await laden()
  }
</script>

{#snippet aktionen(z: Zugang)}
  {@const s = stand(z)}
  {#if verwaltet()}
    {#if startbar() && (s === 'laeuftab' || s === 'abgelaufen')}<a class="btn" class:primary={s === 'abgelaufen'} href={verbinden(z.bank_connection_id)}>{t('bzg.neu')}</a>{/if}
    {#if s !== 'abgelaufen'}<button type="button" class="btn" disabled={busy === z.bank_connection_id} onclick={() => abrufen(z)}>{t('bzg.abruf')}</button>{/if}
  {/if}
{/snippet}

{#if kompakt}
  {#if liste && !gezeigt.length && startbar() && verwaltet()}
    <div class="naechster" data-testid="bank-cta">
      {#if leer}
        <p><strong>{t('bzg.leer.titel')}</strong><br />{t('bzg.leer.text')}</p>
        <span class="actions left"><a class="btn primary" href={verbinden()}>{t('bzg.verbinden')}</a><a class="link-btn" href="#/eingang/import">{t('bzg.datei')}</a></span>
      {:else}
        <p>{t('bzg.cta')}</p>
        <a class="btn primary" href={verbinden()}>{t('bzg.verbinden')}</a>
      {/if}
    </div>
  {/if}
  {#each gezeigt as z (z.bank_connection_id)}
    {@const s = stand(z)}
    <div class="naechster" class:attn={s !== 'aktiv'} data-testid="bankzugang">
      <p>
        <strong>{t('bzg.titel')} {z.aspsp_name}</strong> <span class="status" class:an={s === 'aktiv'} class:attn={s !== 'aktiv'}>{standText(z)}</span><br />
        <span class="small">{zeile(z)}</span>
      </p>
      <span class="actions left">{@render aktionen(z)}<a class="link-btn" href="#/konto/automatisierung/schnittstellen/bankkonto">{t('bank.konten')}</a></span>
    </div>
  {/each}
  <Refusal {error} />
{:else}
  <ul class="rows zugaenge">
    {#each gezeigt as z (z.bank_connection_id)}
      {@const s = stand(z)}
      <li data-testid="bankzugang">
        <p><strong>{z.aspsp_name}</strong> <span class="status" class:an={s === 'aktiv'} class:attn={s !== 'aktiv'}>{standText(z)}</span></p>
        <p class="small quiet">{t(z.psu_type === 'personal' ? 'bzg.art.personal' : 'bzg.art.business')}{#if z.bank_accounts.length}{' · '}{t('bzg.konten', { konten: z.bank_accounts.map((k) => `${k.name} (${k.iban.slice(-4)})`).join(', ') })}{/if}</p>
        <p class="small">{zeile(z)}</p>
        {#if verwaltet()}
          <div class="actions left">
            {@render aktionen(z)}
            {#if z.state === 'active'}<button type="button" class="btn" onclick={() => ((trennen = z), (frage = true))}>{t('bzg.trennen')}<span class="sr"> {z.aspsp_name}</span></button>{/if}
          </div>
        {/if}
      </li>
    {/each}
  </ul>
  <Refusal {error} />
  {#if startbar() && verwaltet()}<p><a class="btn" href={verbinden()}>{t('bzg.verbinden')}</a></p>{/if}
{/if}

<Confirm bind:open={frage} title={t('bzg.trennen.frage', { bank: trennen?.aspsp_name ?? '' })} action={t('bzg.trennen')} onconfirm={getrennt}>
  <p>{t('bzg.trennen.zeile')}</p>
</Confirm>

<style>
  .zugaenge > li {
    display: grid;
    gap: var(--s1);
    padding: var(--s3) 0;
    border-bottom: var(--hairline);
  }
  .zugaenge p {
    margin: 0;
  }
  .zugaenge .status {
    margin-left: var(--s2);
  }
</style>
