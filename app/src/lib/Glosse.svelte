<script lang="ts">
  // A text whose German term carries its English gloss in parentheses ("Steuernummer (tax number)")
  // shows the term with the gloss as its tooltip (the prototype's term pattern), not the parentheses.
  import { tip } from './tip'
  let { text }: { text: string } = $props()
  const teile = $derived(text.split(/(\S+ \([a-z][^)]*\))/).map((x) => x.match(/^(\S+) \(([a-z][^)]*)\)$/) ?? x))
</script>

{#each teile as x, i (i)}{#if typeof x === 'string'}{x}{:else}<button type="button" class="term" use:tip={x[2]}>{x[1]}</button>{/if}{/each}
