<script lang="ts">
  // The switcher between the Mandanten of the Account. Switching keeps the section where that
  // makes sense; the screen is rebuilt, so nothing of the Mandant left behind stays visible.
  import { app, wechseln } from '../lib/app.svelte'
  import { t } from '../lib/i18n.svelte'
  import { tip } from '../lib/tip'

  let { id }: { id: string } = $props()
</script>

<label class="mandant" for={id}>
  <span class="sr">{t('mandant.label')}</span>
  <select
    {id}
    value={app.mandant?.mandant_id ?? ''}
    use:tip={t('mandant.tip')}
    onchange={(e) => {
      const v = e.currentTarget.value
      e.currentTarget.value = app.mandant?.mandant_id ?? ''
      wechseln(v)
    }}
  >
    {#if !app.mandant}<option value="">{t('mandant.keiner')}</option>{/if}
    {#each app.mandanten as m (m.mandant_id)}<option value={m.mandant_id}>{m.anzeigename}</option>{/each}
    <option value="neu">{t('mandant.anlegen')}</option>
  </select>
</label>
