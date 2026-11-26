<script lang="ts">
  // The Freigaberichtlinie as a sheet: per Freigabeklasse (row) and Actor (column) "darf allein",
  // optionally up to an amount, or "fragt nach". The row Übermittlung has one fixed cell: only a
  // human of the Mandant gives the Freigabe. Every change applies at once.
  import { command, query, type Schemas } from '../lib/api'
  import { t } from '../lib/i18n.svelte'
  import type { Key } from '../lib/strings'
  import { tip } from '../lib/tip'
  import { toast } from '../lib/toast.svelte'
  import { cent, eingabe, dezimal } from '../lib/buch'
  import Sheet from '../lib/Sheet.svelte'
  import Refusal from '../lib/Refusal.svelte'

  let { geaendert }: { geaendert: () => void } = $props()
  const basis = '#/konto/automatisierung'
  const SPALTEN = ['teammitglied', 'regel', 'agent', 'api_schluessel'] as const
  let tabelle = $state<Schemas['Tabelle'] | null>(null)
  let error = $state<unknown>(null)
  query('approval_policy.table', {}).then((x) => (tabelle = x), (e) => (error = e))

  const zeige = (b: string | number | null | undefined) => (b == null ? '' : eingabe(cent(String(b))))
  async function setzen(klasse: Schemas['Freigabeklasse'], spalte: (typeof SPALTEN)[number], entscheidung: Schemas['Entscheidung'], bis: string) {
    error = null
    try {
      tabelle = await command('approval_policy.set_cell', { approval_class: klasse, column: spalte, entscheidung, until_amount: entscheidung === 'darf_allein' && cent(bis) !== null ? dezimal(cent(bis)!) : null })
      toast(t('toast.gespeichert'))
      geaendert()
    } catch (e) {
      error = e
      tabelle = await query('approval_policy.table', {}).catch(() => tabelle)
    }
  }
</script>

<Sheet title={t('fp.titel')} sub={t('fp.tip')} close={basis} trail={[[t('konto.titel'), '#/konto'], [t('konto.tab.automatisierung'), basis]]} wide>
  <Refusal {error} />
  {#if tabelle}
    <table class="policy" aria-label={t('fp.titel')}>
      <thead>
        <tr><th scope="col" use:tip={t('term.freigabeklasse.tip')}>{t('fp.klasse')}</th>{#each SPALTEN as sp (sp)}<th scope="col" use:tip={t(`fp.spalte.${sp}.tip` as Key)}>{t(`fp.spalte.${sp}` as Key)}</th>{/each}</tr>
      </thead>
      <tbody>
        {#each tabelle.rows as z (z.approval_class)}
          <tr data-klasse={z.approval_class}>
            <th scope="row"><span use:tip={t(`klasse.${z.approval_class}.tip` as Key)}>{t(`fp.zeile.${z.approval_class}` as Key)}</span></th>
            {#if z.approval_class === 'filing'}
              <td colspan="4"><strong use:tip={t('fp.mensch.tip')}>{t('fp.mensch')}</strong> <span class="quiet">{t('fp.mensch.zeile')}</span></td>
            {:else}
              {#each SPALTEN as sp (sp)}
                {@const c = z.cells[sp]}
                {@const label = `${t(`fp.zeile.${z.approval_class}` as Key)}, ${t(`fp.spalte.${sp}` as Key)}`}
                <td>
                  {#if c?.fest && c.text}
                  <span class="quiet">{c.text}</span>
                  {:else}
                  <select aria-label={label} value={c?.entscheidung ?? 'fragt_nach'} disabled={c?.fest} onchange={(e) => setzen(z.approval_class, sp, e.currentTarget.value as Schemas['Entscheidung'], zeige(c?.until_amount))}>
                    <option value="darf_allein">{t('fp.darf_allein')}</option>
                    <option value="fragt_nach">{t('fp.fragt_nach')}</option>
                  </select>
                  {/if}
                  {#if c?.entscheidung === 'darf_allein' && (z.approval_class === 'ledger_write' || z.approval_class === 'money')}
                    <label class="field inline small"><span>{t('fp.bis')}</span><input inputmode="decimal" aria-label={`${label}: ${t('fp.bis')}`} value={zeige(c.until_amount)} placeholder={t('fp.ohne_grenze')} onchange={(e) => setzen(z.approval_class, sp, 'darf_allein', e.currentTarget.value)} /></label>
                  {/if}
                </td>
              {/each}
            {/if}
          </tr>
        {/each}
      </tbody>
    </table>
    <p class="quiet">{t('fp.fuss')}</p>
  {/if}
  {#snippet foot()}<span class="quiet">{t('fp.sofort')}</span><a class="btn primary" href={basis}>{t('aktion.fertig')}</a>{/snippet}
</Sheet>
