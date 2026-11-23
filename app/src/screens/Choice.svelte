<script lang="ts">
  // A real decision: two or three options, each with one line on what follows from it. That line
  // and the mark "üblich" exist only where a knowledge-base document backs them (strings.ts names
  // it); an option without one is asked without the line.
  import { t } from '../lib/i18n.svelte'
  import type { Key } from '../lib/strings'

  let {
    name,
    frage,
    value = $bindable(),
    options,
    ueblich,
    ueblichQuelle,
  }: { name: string; frage: string; value: string; options: [string, string, Key | null][]; ueblich?: string; ueblichQuelle?: Key } = $props()
</script>

<fieldset class="choice">
  <legend>{frage}</legend>
  {#each options as [v, label, folge] (v)}
    <label class="option" class:on={value === v}>
      <input type="radio" {name} value={v} bind:group={value} />
      <span>
        <span class="option-label">{label}{#if ueblich === v && ueblichQuelle}<span class="pill">{t('ueblich')}</span>{/if}</span>
        {#if folge}<span class="quiet">{t(folge)}</span>{/if}
      </span>
    </label>
  {/each}
</fieldset>
