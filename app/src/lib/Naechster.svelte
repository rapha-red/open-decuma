<script lang="ts">
  // "Nächster Schritt": one plain sentence and at most one action.
  import { t } from './i18n.svelte'
  let { text, action, href, attn = false }: { text: string; action?: string; href?: string; attn?: boolean } = $props()
</script>

<div class="naechster" class:attn>
  <p><span class="label">{t('naechster.label')}</span> {text}</p>
  {#if action && href}<a class="btn" {href}>{action}</a>{/if}
</div>
