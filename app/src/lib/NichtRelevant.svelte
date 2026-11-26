<script lang="ts">
  import Glosse from './Glosse.svelte'
  // "Ohne Buchung erledigen" and "Nicht relevant": a reason from a short list plus a note. It counts
  // nowhere; the Command-Log keeps the Begründung. The instance refuses it without a reason.
  import { command } from './api'
  import { t } from './i18n.svelte'
  import type { Key } from './strings'
  import Confirm from './Confirm.svelte'

  let { open = $bindable(false), vorgangId, titel, ondone }: { open: boolean; vorgangId: string; titel: string; ondone: () => void } = $props()
  let grund = $state('')
  let notiz = $state('')
  $effect(() => {
    if (open) (grund = ''), (notiz = '')
  })
  async function erledigen() {
    await command('vorgang.ohne_buchung_erledigen', { vorgang_id: vorgangId, grund: (grund || undefined) as never, notiz: notiz.trim() || undefined })
    ondone()
  }
</script>

<Confirm bind:open title={titel} action={t('erledigen.aktion')} onconfirm={erledigen}>
  <label class="field">
    <span>{t('erledigen.grund')}</span>
    <select bind:value={grund}>
      <option value="">{t('erledigen.grund.waehlen')}</option>
      {#each ['kein_geschaeftsvorfall', 'privat', 'doppelt', 'kein_beleg', 'sonstiges'] as g (g)}<option value={g}>{t(`grund.${g}` as Key)}</option>{/each}
    </select>
  </label>
  <label class="field"><span>{t('erledigen.notiz')}</span><input bind:value={notiz} /></label>
  <p class="quiet"><Glosse text={t('erledigen.zeile')} /></p>
</Confirm>
