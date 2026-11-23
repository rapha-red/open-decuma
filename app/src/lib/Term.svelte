<script lang="ts">
  // A domain term: German in both languages, one tooltip that explains it.
  import { t } from './i18n.svelte'
  import { tip } from './tip'
  import type { Key } from './strings'
  let { k }: { k: Key & `term.${string}` } = $props()
</script>

<button type="button" class="term" use:tip={t(`${k}.tip` as Key)}>{t(k)}</button>
