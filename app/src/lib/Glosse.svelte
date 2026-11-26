<script lang="ts">
  // A text whose German term carries its English gloss in parentheses ("Steuernummer (tax number)")
  // shows the term with the gloss as its tooltip (the prototype's term pattern), not the parentheses.
  // A gloss starts lower-case unless `gross` (a card that also glosses "USt-IdNr. (VAT ID)").
  // Only the English texts carry glosses; German text stays as it is.
  // Inside a link (`imLink`) the term is no button of its own; the tooltip still comes on hover.
  import { tip } from './tip'
  import { lang } from './i18n.svelte'
  let { text, imLink = false, gross = false }: { text: string; imLink?: boolean; gross?: boolean } = $props()
  const muster = $derived(gross ? /^(\p{L}\S*) \(([^)]+)\)$/u : /^(\p{L}\S*) \(([a-z][^)]*)\)$/u)
  const teile = $derived(lang() !== 'en' ? [text] : text.split(/(\p{L}\S* \([^)]+\))/u).map((x) => x.match(muster) ?? x))
</script>

{#each teile as x, i (i)}{#if typeof x === 'string'}{x}{:else if imLink}<span class="term" use:tip={x[2]}>{x[1]}</span>{:else}<button type="button" class="term" use:tip={x[2]}>{x[1]}</button>{/if}{/each}
