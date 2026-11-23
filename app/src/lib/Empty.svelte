<script lang="ts">
  // Empty state: a headline, one sentence, at most one button.
  import type { Snippet } from 'svelte'
  let { title, text, children }: { title: string; text: string; children?: Snippet } = $props()
</script>

<div class="empty">
  <h3>{title}</h3>
  <p class="quiet">{text}</p>
  {#if children}{@render children()}{/if}
</div>
