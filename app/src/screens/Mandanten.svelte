<script lang="ts">
  import Glosse from '../lib/Glosse.svelte'
  // The Mandanten of the Account as a sheet, with "Weiteren Mandanten anlegen" (short form).
  import { command, type Schemas } from '../lib/api'
  import { app, laden, wechseln } from '../lib/app.svelte'
  import { t, datum } from '../lib/i18n.svelte'
  import { go } from '../lib/router.svelte'
  import { tip } from '../lib/tip'
  import type { Key } from '../lib/strings'
  import Sheet from '../lib/Sheet.svelte'
  import Table, { type Col } from '../lib/Table.svelte'
  import Refusal from '../lib/Refusal.svelte'
  import { FORMEN, type Rechtsform } from '../lib/mandant'

  let { neu }: { neu: boolean } = $props()
  type M = Schemas['MandantKurz'] & { erstellt_am?: string }
  const zurueck = '#/konto/unternehmen'
  const trail: [string, string][] = [[t('konto.titel'), zurueck]]
  const arten: Schemas['Mandantenart'][] = ['juristische_person', 'personengesellschaft', 'natuerliche_person']
  const artLabel = (a: string) => t(`art.${a}` as Key)
  const cols: Col<M>[] = [
    { key: 'anzeigename', label: t('feld.anzeigename'), sort: true, value: (m) => m.display_name },
    { key: 'mandantenart', label: t('feld.mandantenart'), tip: t('feld.mandantenart.tip'), sort: true, options: arten.map((a) => [a, artLabel(a)]), value: (m) => artLabel(m.mandantenart) },
    { key: 'erstellt_am', label: t('mandanten.angelegt'), sort: true, date: true, value: (m) => datum(m.erstellt_am) },
  ]

  let name = $state('')
  let art = $state<Schemas['Mandantenart']>('juristische_person')
  let form = $state<Rechtsform | ''>('')
  let vorname = $state('')
  let nachname = $state('')
  let error = $state<unknown>(null)
  let busy = $state(false)
  const key = crypto.randomUUID()

  let rahmen = $state('skr04')
  async function anlegen(e: SubmitEvent) {
    e.preventDefault()
    busy = true
    error = null
    try {
      const natuerlich = art === 'natuerliche_person'
      const r = await command(
        'mandant.create',
        { display_name: name.trim(), mandantenart: art, rechtsform: natuerlich || !form ? undefined : form, persons: natuerlich ? [{ first_name: vorname.trim(), last_name: nachname.trim() }] : [], kontenrahmen: natuerlich ? undefined : rahmen },
        { idempotencyKey: key },
      )
      await laden()
      wechseln(r.mandant_id)
      go('/konto/unternehmen')
    } catch (err) {
      error = err
    } finally {
      busy = false
    }
  }
</script>

{#if neu}
  <Sheet title={t('mandanten.neu')} close="#/konto/unternehmen/mandanten" trail={[...trail, [t('mandanten.titel'), '#/konto/unternehmen/mandanten']]}>
    <form id="mandant-neu" onsubmit={anlegen}>
      <div class="field"><label for="m-name">{t('feld.anzeigename')}</label><input id="m-name" bind:value={name} required autocomplete="organization" /></div>
      <div class="field">
        <label for="m-art">{t('feld.mandantenart')}</label>
        <select id="m-art" bind:value={art} onchange={() => (form = '')}>{#each arten as a (a)}<option value={a}>{artLabel(a)}</option>{/each}</select>
      </div>
      {#if art !== 'natuerliche_person'}
        <div class="field">
          <label for="m-form" use:tip={t('thema.rechtsform.tip')}>{t('fakt.rechtsform')}</label>
          <select id="m-form" bind:value={form} required>
            <option value="" disabled>{t('wert.offen')}</option>
            {#each FORMEN[art === 'personengesellschaft' ? 'gesellschaft' : 'firma'] as k (k)}<option value={k}>{t(`rf.${k}` as Key)}</option>{/each}
          </select>
        </div>
      {/if}
      {#if art === 'natuerliche_person'}
        <div class="field"><label for="m-vor">{t('feld.vorname')}</label><input id="m-vor" bind:value={vorname} required autocomplete="given-name" /></div>
        <div class="field"><label for="m-nach">{t('feld.nachname')}</label><input id="m-nach" bind:value={nachname} required autocomplete="family-name" /></div>
      {/if}
      {#if app.profi && art !== 'natuerliche_person'}
        <div class="field"><label for="m-rahmen"><Glosse text={t('feld.kontenrahmen')} imLink /></label><select id="m-rahmen" bind:value={rahmen}><option value="skr04">SKR04</option><option value="skr03">SKR03</option></select></div>
        <p class="quiet small">{t('feld.kontenrahmen.fest')}</p>
      {/if}
      <Refusal {error} />
    </form>
    {#snippet foot()}
      <a class="btn" href="#/konto/unternehmen/mandanten">{t('aktion.abbrechen')}</a>
      <button class="btn primary" form="mandant-neu" disabled={busy}>{t('mandant.create')}</button>
    {/snippet}
  </Sheet>
{:else}
  <Sheet title={t('mandanten.titel')} close={zurueck} {trail}>
    <Table label={t('mandanten.titel')} columns={cols} liste="mandant.list" csv="mandanten.csv">
      {#snippet actions(m)}
        {#if m.mandant_id === app.mandant?.mandant_id}<span class="quiet">{t('mandanten.aktiv')}</span>
        {:else}<button type="button" class="btn" onclick={() => (wechseln(m.mandant_id), go('/konto/unternehmen'))}>{t('mandanten.oeffnen')}<span class="sr"> {m.display_name}</span></button>{/if}
      {/snippet}
    </Table>
    {#snippet foot()}
      <a class="btn primary" href="#/konto/unternehmen/mandanten/neu">{t('mandanten.weitere')}</a>
    {/snippet}
  </Sheet>
{/if}
