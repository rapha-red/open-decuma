<script lang="ts">
  // Breadcrumbs with a back control. On the phone one back control that names its target.
  import { t } from './i18n.svelte'
  import Icon from './Icon.svelte'

  let { trail, current }: { trail: [string, string][]; current: string } = $props()
  const back = $derived(trail[trail.length - 1])
</script>

{#if back}
  <nav class="crumbs" aria-label={t('crumbs.label')}>
    <a class="icon-btn back" href={back[1]} aria-label={t('crumbs.zurueck', { ziel: back[0] })}><Icon name="back" size={18} /></a>
    <a class="back-phone" href={back[1]}><Icon name="back" size={18} />{back[0]}</a>
    <ol>
      {#each trail as [label, href]}<li><a {href}>{label}</a></li>{/each}
      <li aria-current="page">{current}</li>
    </ol>
  </nav>
{/if}
