<script lang="ts">
  import { BALD, type BaldId } from './bald'
  import { t } from './i18n.svelte'
  let { id }: { id: BaldId } = $props()
</script>

<section class="bald" data-bald={id} aria-labelledby={`bald-${id}`}>
  <h3 id={`bald-${id}`}>{t(BALD[id].titel)} <span class="pill">{t('bald.label')}</span></h3>
  <p class="quiet">{t(BALD[id].zeile)}</p>
</section>
