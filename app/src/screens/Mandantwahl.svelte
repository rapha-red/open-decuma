<script lang="ts">
  // The switcher between the Mandanten of the Account. Switching keeps the section where that
  // makes sense; the screen is rebuilt, so nothing of the Mandant left behind stays visible.
  import { app, wechseln, betriebWechseln } from '../lib/app.svelte'
  import { t } from '../lib/i18n.svelte'
  import { tip } from '../lib/tip'

  let { id }: { id: string } = $props()
</script>

<div class="mandant">
  <select
    {id}
    aria-label={t('mandant.label')}
    value={app.mandant?.mandant_id ?? ''}
    use:tip={t('mandant.tip')}
    onchange={(e) => {
      const v = e.currentTarget.value
      e.currentTarget.value = app.mandant?.mandant_id ?? ''
      wechseln(v)
    }}
  >
    {#if !app.mandant}<option value="">{t('mandant.keiner')}</option>{/if}
    {#each app.mandanten as m (m.mandant_id)}<option value={m.mandant_id}>{m.display_name}</option>{/each}
    <option value="neu">{t('mandant.create')}</option>
  </select>
</div>
<!-- A natürliche Person with several Betriebe: one Journal per Betrieb, so the shell switches between them (R-F-09). -->
{#if app.betrieb && app.info}
  <div class="mandant">
    <select id={id + '-betrieb'} aria-label={t('bt.label')} value={app.betrieb} use:tip={t('bt.tip')} onchange={(e) => betriebWechseln(e.currentTarget.value)}>
      {#each app.info.betriebe as b (b.id)}<option value={b.id}>{b.bezeichnung}</option>{/each}
    </select>
  </div>
{/if}
