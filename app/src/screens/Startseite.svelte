<script lang="ts">
  // Startseite of this block: greeting and the "Nächster Schritt" of the Mandant. No chat area
  // and no placeholder for it. A Mandant "Privat" sees the Einkommensteuererklärung as "kommt bald".
  import { query } from '../lib/api'
  import { app } from '../lib/app.svelte'
  import { t } from '../lib/i18n.svelte'
  import { bereitschaft, gruppe, themaVon, type Bereitschaft, type MandantInfo } from '../lib/mandant'
  import Naechster from '../lib/Naechster.svelte'
  import Bald from '../lib/Bald.svelte'
  import Refusal from '../lib/Refusal.svelte'

  let info = $state<MandantInfo | null>(null)
  let bereit = $state<Bereitschaft[]>([])
  let error = $state<unknown>(null)
  if (app.mandant)
    Promise.all([query('mandant.lesen', {}), bereitschaft()]).then(
      ([i, b]) => ((info = i), (bereit = b)),
      (e) => (error = e),
    )
  const erste = $derived(bereit.find((b) => !b.bereit) ?? bereit[0])
  const name = $derived(app.account?.anzeigename?.split(' ')[0])
</script>

<section class="page start">
  <h1>{name ? t('start.gruss', { name }) : t('start.gruss.ohne')}</h1>
  <Refusal {error} />
  {#if !app.mandant}
    <Naechster text={t('start.ohne_mandant')} action={t('mandant.anlegen')} href="#/start" />
  {:else if info && erste?.naechster_schritt}
    {#if erste.fehlend.length}
      <Naechster text={erste.naechster_schritt} action={t('naechster.eintragen')} href={`#/konto/unternehmen/${themaVon(erste.fehlend[0].feld, gruppe(info))}`} attn />
    {:else}<Naechster text={erste.naechster_schritt} />{/if}
  {/if}
  {#if info && gruppe(info) === 'privat'}<Bald id="einkommensteuer" />{/if}
</section>
