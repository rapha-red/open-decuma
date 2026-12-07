<script lang="ts">
  // Breadcrumbs with a back control. On the phone one back control that names its target. A Steuern
  // page reached by a cross link leads back to the page it came from and names it on every width.
  import { t } from './i18n.svelte'
  import { quer } from './router.svelte'
  import Icon from './Icon.svelte'

  let { trail, current }: { trail: [string, string][]; current: string } = $props()
  const back = $derived(trail[trail.length - 1])
  const woher = $derived(back ? quer(back[1]) : null)
</script>

{#if back}
  <nav class="crumbs" aria-label={t('crumbs.label')}>
    {#if woher}
      <a class="back-quer" href={woher.hash}><Icon name="back" size={18} />{woher.name || t('aktion.zurueck')}</a>
    {:else}
      <a class="icon-btn back" href={back[1]} aria-label={t('crumbs.zurueck', { ziel: back[0] })}><Icon name="back" size={18} /></a>
      <a class="back-phone" href={back[1]}><Icon name="back" size={18} />{back[0]}</a>
    {/if}
    <ol>
      {#each trail as [label, href]}<li><a {href}>{label}</a></li>{/each}
      <li aria-current="page">{current}</li>
    </ol>
  </nav>
{/if}
