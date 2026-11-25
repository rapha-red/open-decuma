<script lang="ts">
  // The one way a refusal is shown: `detail` and `next_step` as the instance sent them, in the
  // caller's language, without the Command names meant for agents (api.ts ohneBefehle).
  import { Problem } from './api'
  import { t } from './i18n.svelte'

  let { error, id, href }: { error: unknown; id?: string; /** where the next step is done: the step reads as a link */ href?: string } = $props()
  const p = $derived(error instanceof Problem ? error : error ? new Problem({ code: 'internal', detail: String(error) }) : null)
</script>

{#if p}
  <div class="refusal" role="alert" {id} data-code={p.code}>
    {#if p.code === 'offline'}
      <p>{t('fehler.offline')}</p>
    {:else}
      <p>{p.detail}</p>
      {#if p.next_step}<p class="next">{#if href}<a {href}>{p.next_step}</a>{:else}{p.next_step}{/if}</p>{/if}
    {/if}
  </div>
{/if}
