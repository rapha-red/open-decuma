<script lang="ts">
  // The guided steps before the first report (payroll.checklist): who does each (always the person),
  // where, what Decuma prepared; done or open again; a number lands in the payroll settings.
  import { command, query, type QueryResult } from '../../lib/api'
  import { t } from '../../lib/i18n.svelte'
  import Refusal from '../../lib/Refusal.svelte'

  let { geaendert }: { geaendert?: () => void } = $props()
  let c = $state<QueryResult<'payroll.checklist'> | null>(null)
  let error = $state<unknown>(null)
  let fehler = $state<unknown>(null)
  const werte = $state<Record<string, string>>({})
  async function laden() {
    try {
      c = await query('payroll.checklist', {})
      for (const s of c.steps) werte[s.step] ??= s.value ?? ''
    } catch (e) {
      error = e
    }
  }
  laden()
  async function setzen(step: string, done: boolean, mitWert: boolean) {
    fehler = null
    try {
      await command('payroll.record_checklist_step', { step, done, value: mitWert && werte[step].trim() ? werte[step].trim() : null })
      await laden()
      geaendert?.()
    } catch (e) {
      fehler = e
    }
  }
</script>

<section class="block" data-testid="checkliste">
  <h2 class="list-head">{t('lohn.cl.titel')}</h2>
  <p class="small quiet">{t('lohn.cl.zeile')}</p>
  <Refusal {error} />
  <Refusal error={fehler} />
  {#if c}
    <ol class="schritte">
      {#each c.steps as s (s.step)}
        <li data-step={s.step}>
          <div class="kopf">
            <strong>{s.title}</strong>
            <span class="status {s.done ? 'an' : ''}">{s.done ? t('lohn.cl.ist_erledigt') : s.who}</span>
          </div>
          <p class="small"><span class="quiet">{t('lohn.cl.wo')}:</span> {s.where}</p>
          <p class="small"><span class="quiet">{t('lohn.cl.decuma')}:</span> {s.prepared}</p>
          <p class="small quiet">{s.note}</p>
          <div class="aktion">
            {#if s.setting === 'minijob_lastschriftmandat'}
              <label class="check"><input type="checkbox" checked={werte[s.step] === 'minijob_zentrale'} onchange={(e) => (werte[s.step] = e.currentTarget.checked ? 'minijob_zentrale' : '')} /> <span>{t('lohn.cl.mandat')}</span></label>
            {:else if s.setting}
              <label class="field"><span>{t('lohn.cl.wert')}</span><input class="mono" bind:value={werte[s.step]} autocomplete="off" /></label>
            {/if}
            {#if s.done}
              <button type="button" class="btn" onclick={() => setzen(s.step, false, false)}>{t('lohn.cl.offen')}</button>
            {:else}
              <button type="button" class="btn" onclick={() => setzen(s.step, true, true)}>{t('lohn.cl.erledigt')}</button>
            {/if}
          </div>
        </li>
      {/each}
    </ol>
  {/if}
</section>

<style>
  .block {
    margin-top: var(--s6);
  }
  .schritte {
    display: grid;
    gap: var(--s3);
    padding-left: var(--s4);
  }
  .schritte li {
    border-bottom: var(--hairline);
    padding-bottom: var(--s3);
  }
  .kopf {
    display: flex;
    flex-wrap: wrap;
    justify-content: space-between;
    gap: var(--s2);
  }
  .schritte p {
    margin: var(--s1) 0;
  }
  .aktion {
    display: flex;
    flex-wrap: wrap;
    align-items: end;
    gap: var(--s2);
    margin-top: var(--s2);
  }
</style>
