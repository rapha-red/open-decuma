<script lang="ts">
  // A source of the knowledge base as a link with a readable title, never a file path. A tooltip
  // holds no link, so a source stands next to the term it explains.
  import { t } from './i18n.svelte'
  import type { Key } from './strings'
  import { KB, kbKey, kbUrl } from './est.svelte'

  let { kb, label = true }: { kb: string; label?: boolean } = $props()
  const k = $derived(kbKey(kb))
  const titel = $derived(k ? t(`kb.${k}` as Key) : (kb.split('/').pop() ?? kb).replace(/\.md$/, '').replace(/-/g, ' '))
</script>

<span class="quelle">{#if label}{t('es.quelle')}: {/if}<a href={kbUrl(k ? KB[k] : kb)} target="_blank" rel="noopener noreferrer">{titel}<span aria-hidden="true">&nbsp;↗</span></a></span>
