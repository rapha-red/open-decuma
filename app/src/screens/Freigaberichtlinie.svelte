<script lang="ts">
  // Konto > Automatisierung > Freigaberichtlinie: who may do what alone, as the table of
  // freigaberichtlinie.tabelle. Rows Buchung, Zahlung, Kommunikation, Sammelkorrektur (Work 1b),
  // Übermittlung; a fixed cell shows its text (Regel x Sammelkorrektur: "nie").
  import { command, query, type QueryResult } from '../lib/api'
  import { t } from '../lib/i18n.svelte'
  import type { Key } from '../lib/strings'
  import { tip } from '../lib/tip'
  import Refusal from '../lib/Refusal.svelte'

  const SPALTEN = ['teammitglied', 'regel', 'agent', 'api_schluessel'] as const
  let tab = $state<QueryResult<'freigaberichtlinie.tabelle'> | null>(null)
  let error = $state<unknown>(null)
  query('freigaberichtlinie.tabelle', {}).then((x) => (tab = x), (e) => (error = e))

  async function setzen(z: QueryResult<'freigaberichtlinie.tabelle'>['zeilen'][number], spalte: (typeof SPALTEN)[number], entscheidung: string) {
    error = null
    try {
      tab = await command('freigaberichtlinie.zelle_setzen', { freigabeklasse: z.freigabeklasse, spalte, entscheidung: entscheidung as 'darf_allein' | 'fragt_nach' })
    } catch (e) {
      error = e
    }
  }
</script>

<h2 class="section-title">{t('auto.richtlinie')}</h2>
<p class="quiet">{t('fp.text')}</p>
{#if tab}
  <div class="scroll">
    <table>
      <caption class="sr">{t('auto.richtlinie')}</caption>
      <thead><tr><th scope="col"></th>{#each SPALTEN as sp (sp)}<th scope="col">{t(`fa.${sp}` as Key)}</th>{/each}</tr></thead>
      <tbody>
        {#each tab.zeilen as z (z.freigabeklasse)}
          <tr data-klasse={z.freigabeklasse}>
            <th scope="row"><span use:tip={t(`klasse.${z.freigabeklasse}.tip` as Key)}>{t(`klasse.${z.freigabeklasse}` as Key)}</span></th>
            {#each SPALTEN as sp (sp)}
              {@const c = z.zellen[sp]}
              <td>
                {#if c?.fest}
                  <span class="quiet">{c.text}</span>
                {:else if c}
                  <select aria-label={`${t(`klasse.${z.freigabeklasse}` as Key)}, ${t(`fa.${sp}` as Key)}`} value={c.entscheidung} onchange={(e) => setzen(z, sp, (e.currentTarget as HTMLSelectElement).value)}>
                    <option value="darf_allein">{t('fp.allein')}</option>
                    <option value="fragt_nach">{t('fp.fragt')}</option>
                  </select>
                {/if}
              </td>
            {/each}
          </tr>
        {/each}
      </tbody>
    </table>
  </div>
{/if}
<Refusal {error} />

<style>
  .scroll {
    overflow-x: auto;
    max-width: 100%;
  }
  table {
    border-collapse: collapse;
  }
  th,
  td {
    padding: var(--s2, 8px);
    text-align: left;
  }
</style>
