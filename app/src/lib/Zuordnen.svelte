<script lang="ts">
  // "Zu einer Buchung hinzufügen": the Beleg becomes further evidence of a Buchung that exists;
  // no second Buchung. The Buchung is picked from the Journal by text, amount or number.
  import { command, type Schemas } from './api'
  import { t, datum } from './i18n.svelte'
  import { liste } from './liste'
  import { geld } from './buch'
  import Confirm from './Confirm.svelte'

  let { open = $bindable(false), belegId, titel, ondone }: { open: boolean; belegId: string; titel: string; ondone: () => void } = $props()
  type Bu = Schemas['Buchung']
  let suche = $state('')
  let treffer = $state<Bu[]>([])
  let gewaehlt = $state('')
  $effect(() => {
    if (!open) return
    const q = suche
    liste<Bu>('journal.liste', { q: q || undefined, filter: { art: 'buchung' }, sort: '-nummer', seite: 1, pro: 25 }).then(
      (p) => (treffer = p.rows.filter((b) => !b.storniert_durch)),
      () => (treffer = []),
    )
  })
  async function zuordnen() {
    await command('beleg.zuordnen', { beleg_id: belegId, buchung_id: gewaehlt })
    ondone()
  }
</script>

<Confirm bind:open title={titel} action={t('belege.zuordnen')} onconfirm={zuordnen}>
  <label class="field"><span>{t('zuordnen.suchen')}</span><input type="search" bind:value={suche} /></label>
  <fieldset class="choice">
    <legend class="sr">{t('zuordnen.buchung')}</legend>
    {#each treffer as b (b.buchung_id)}
      <label class="option" class:on={gewaehlt === b.buchung_id}>
        <input type="radio" name="zuordnen" value={b.buchung_id} bind:group={gewaehlt} />
        <span><span class="option-label">{t('buchung.nummer', { n: b.nummer })} · {b.text}</span><span class="quiet">{datum(b.datum)} · {geld(b.soll)}</span></span>
      </label>
    {:else}
      <p class="quiet">{t('zuordnen.keine')}</p>
    {/each}
  </fieldset>
</Confirm>
