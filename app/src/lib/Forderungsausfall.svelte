<script lang="ts">
  // "Forderungsausfall buchen" behind the confirmation dialog (#124): the day, the reason (the
  // events of Abschnitt 17.1 Abs. 12, 13 and 16 UStAE or the person's decision) and the required
  // Begründung; receivable.write_off writes off the rest and corrects the Umsatzsteuer.
  import { command } from './api'
  import { t } from './i18n.svelte'
  import { toast } from './toast.svelte'
  import { geld } from './buch'
  import { heute } from './mandant'
  import type { Key } from './strings'
  import Confirm from './Confirm.svelte'

  let { open = $bindable(false), postenId, betrag, ondone }: { open: boolean; postenId: string; betrag: string | number; ondone: () => unknown } = $props()

  const GRUENDE = ['uneinbringlich', 'insolvenz', 'vorlaeufiger_verwalter', 'abweisung_mangels_masse'] as const
  const BEFUGNISSE = ['stark', 'zustimmungsvorbehalt', 'forderungseinzug', 'kassenfuehrung', 'keine'] as const
  const f = $state({ datum: heute(), grund: 'uneinbringlich' as (typeof GRUENDE)[number], befugnis: 'stark' as (typeof BEFUGNISSE)[number], begruendung: '' })

  async function buchen() {
    await command(
      'receivable.write_off',
      { open_item_id: postenId, date: f.datum, reason: f.grund, befugnis: f.grund === 'vorlaeufiger_verwalter' ? f.befugnis : undefined },
      { idempotencyKey: crypto.randomUUID(), begruendung: f.begruendung.trim() },
    )
    toast(t('opd.aus.gebucht'))
    f.begruendung = ''
    await ondone()
  }
</script>

<Confirm bind:open title={t('opd.aus.q', { amount: geld(betrag) })} action={t('opd.aus.do')} disabled={!f.begruendung.trim()} onconfirm={buchen}>
  <p>{t('opd.aus.line')}</p>
  <label class="field"><span>{t('opd.aus.grund')}</span><select bind:value={f.grund}>{#each GRUENDE as g (g)}<option value={g}>{t(`opd.aus.grund.${g}` as Key)}</option>{/each}</select></label>
  {#if f.grund === 'vorlaeufiger_verwalter'}
    <label class="field"><span>{t('opd.aus.befugnis')}</span><select bind:value={f.befugnis}>{#each BEFUGNISSE as b (b)}<option value={b}>{t(`opd.aus.befugnis.${b}` as Key)}</option>{/each}</select></label>
  {/if}
  <label class="field"><span>{t('opd.aus.datum')}</span><input type="date" bind:value={f.datum} max={heute()} required /></label>
  <label class="field"><span>{t('opd.aus.begruendung')}</span><textarea bind:value={f.begruendung} rows="2" placeholder={t('opd.aus.begruendung.bsp')} required></textarea></label>
</Confirm>
