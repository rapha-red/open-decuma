<script lang="ts">
  // The one way a refusal is shown: `detail` and `next_step` as the instance sent them, in the
  // caller's language, without the Command names meant for agents (api.ts ohneBefehle). The
  // instance words them for a person (X-Decuma-Client: web); an internal error or a fault of the
  // app itself shows a plain line, its text goes to the console only.
  import { Problem } from './api'
  import { t } from './i18n.svelte'
  import KeinMandant from './KeinMandant.svelte'

  let { error, id, href }: { error: unknown; id?: string; /** where the next step is done: the step reads as a link */ href?: string } = $props()
  const p = $derived(error instanceof Problem ? error : error ? new Problem({ code: 'internal', detail: String(error) }) : null)
  $effect(() => {
    if (p?.code === 'internal') console.error(error)
  })
</script>

{#if p?.code === 'kein_mandant'}
  <KeinMandant />
{:else if p}
  <div class="refusal" role="alert" {id} data-code={p.code}>
    {#if p.code === 'offline'}
      <p>{t('fehler.offline')}</p>
    {:else if p.code === 'internal'}
      <p>{t('fehler.intern')}</p>
    {:else}
      <p>{p.detail}</p>
      {#if p.next_step}<p class="next">{#if href}<a {href}>{p.next_step}</a>{:else}{p.next_step}{/if}</p>{/if}
    {/if}
  </div>
{/if}
