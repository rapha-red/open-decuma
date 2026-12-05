<script lang="ts">
  // Eingang > Rückfragen gebuchter Vorgänge: the one-off repair of questions left open on cases
  // booked before every booking settled them. First what `question.settle_booked` would do
  // (`question.count_booked_open`, by kind), then the run after a confirm; the Inhaber's (the
  // server decides).
  import { command, query, type Schemas } from '../lib/api'
  import { t } from '../lib/i18n.svelte'
  import { toast } from '../lib/toast.svelte'
  import type { Key } from '../lib/strings'
  import Sheet from '../lib/Sheet.svelte'
  import Refusal from '../lib/Refusal.svelte'
  import Confirm from '../lib/Confirm.svelte'

  let { close }: { close: string } = $props()
  let stand = $state<Schemas['BookedOpen'] | null>(null)
  let error = $state<unknown>(null)
  let frage = $state(false)
  /** What the run did, kept in the sheet (the toast sits behind it). */
  let ergebnis = $state('')
  const laden = () =>
    query('question.count_booked_open', {}).then(
      (r) => (stand = r),
      (e) => (error = e),
    )
  laden()

  const KNOWN = ['kategorie_waehlen', 'reading_question', 'empfaenger_weicht_ab']
  const art = (kind: string) => t(`bereinigen.art.${KNOWN.includes(kind) ? kind : 'andere'}` as Key)
  const kinds = $derived(stand?.kinds ?? [])
  const n = $derived(kinds.filter((k) => k.withdrawn).reduce((s, k) => s + k.count, 0))

  async function schliessen() {
    const r = await command('question.settle_booked', {})
    ergebnis = t('bereinigen.fertig', { n: r.questions.filter((q) => q.withdrawn).length })
    toast(ergebnis)
    await laden()
  }
</script>

<Sheet title={t('bereinigen.titel')} sub={t('bereinigen.sub')} {close} trail={[[t('nav.eingang'), close]]}>
  {#if stand}
    {#if ergebnis}<p class="note" role="status">{ergebnis}</p>{/if}
    <ul class="rows" data-testid="bereinigen-arten">
      {#each kinds as k (`${k.kind}-${k.withdrawn}`)}
        <li class="row static" data-withdrawn={k.withdrawn}>
          {#if k.withdrawn}{t('bereinigen.zu', { art: art(k.kind), n: k.count })}
          {:else if k.vorsteuer}{t('bereinigen.vorsteuer', { n: k.count })}
          {:else}{t('bereinigen.offen', { art: art(k.kind), n: k.count })}{/if}
        </li>
      {/each}
    </ul>
    {#if !n}<p class="quiet">{t('bereinigen.keine')}</p>{/if}
  {/if}
  <Refusal {error} />

  {#snippet foot()}
    <a class="btn" href={close}>{t(n ? 'aktion.abbrechen' : 'aktion.fertig')}</a>
    {#if n}<button type="button" class="btn primary" onclick={() => (frage = true)}>{t('bereinigen.schliessen', { n })}</button>{/if}
  {/snippet}
</Sheet>

<Confirm bind:open={frage} title={t('bereinigen.frage', { n })} action={t('bereinigen.schliessen', { n })} onconfirm={schliessen}>
  <p>{t('bereinigen.folge')}</p>
</Confirm>

<style>
  .row {
    grid-template-columns: minmax(0, 1fr);
  }
</style>
