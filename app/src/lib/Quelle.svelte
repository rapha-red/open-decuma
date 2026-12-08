<script lang="ts">
  // A source of the knowledge base as a link with a readable title, never a file path; the title
  // alone while the document is not published (lib/kb.ts). A tooltip
  // holds no link, so a source stands next to the term it explains.
  import { t } from './i18n.svelte'
  import type { Key } from './strings'
  import { KB, kbKey, kbUrl } from './est.svelte'
  import { kbTitel } from './kb'

  let { kb, label = true }: { kb: string; label?: boolean } = $props()
  const k = $derived(kbKey(kb))
  const url = $derived(kbUrl(k ? KB[k] : kb))
  const titel = $derived(k ? t(`kb.${k}` as Key) : (kbTitel(kb) ?? (kb.split('/').pop() ?? kb).replace(/\.md$/, '').replace(/-/g, ' ')))
</script>

<span class="quelle">{#if label}{t('es.quelle')}:{' '}{/if}{#if url}<a href={url} target="_blank" rel="noopener noreferrer">{titel}<span aria-hidden="true">&nbsp;↗</span></a>{:else}{titel}{/if}</span>
