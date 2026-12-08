<script lang="ts">
  // Alle Mandanten: a list and nothing more. Every Mandant the person can open, held or reached
  // through a Zugriff, with its kind, its Kunde, what waits there (open Rückfragen; for a Zugriff
  // also Meldungen without a Prüfvermerk), the next Frist and "Öffnen". It owns no data and does
  // nothing across Mandanten; the row menu leads into one Mandant or gives up a Zugriff.
  import { app, laden, wechseln } from '../lib/app.svelte'
  import { command, type Schemas } from '../lib/api'
  import { t, datum } from '../lib/i18n.svelte'
  import { go } from '../lib/router.svelte'
  import { tip } from '../lib/tip'
  import { toast } from '../lib/toast.svelte'
  import Table, { type Col } from '../lib/Table.svelte'
  import Confirm from '../lib/Confirm.svelte'
  import Icon from '../lib/Icon.svelte'
  import type { Key } from '../lib/strings'

  type Z = Schemas['KanzleiZeile']
  const zahl = (n: number, k: 'kan.fragen' | 'kan.ohne') => (n === 1 ? t(`${k}.1` as Key) : t(k, { n }))
  const art = (z: Z) => t(z.household ? 'kan.art.haushalt' : 'kan.art.unternehmen')
  const wartet = (z: Z) => [z.questions_open && zahl(z.questions_open, 'kan.fragen'), z.meldungen_ohne_pruefvermerk && zahl(z.meldungen_ohne_pruefvermerk, 'kan.ohne')].filter(Boolean) as string[]
  // the Kunden to filter by: those of the Account's Mandanten
  const kunden = $derived([...new Set(app.mandanten.map((m) => m.client).filter((c): c is string => !!c))].sort((a, b) => a.localeCompare(b)))
  const cols = $derived<Col<Z>[]>([
    { key: 'display_name', label: t('kan.col.mandant'), sort: true, main: true, value: (z) => z.display_name },
    { key: 'household', label: t('kan.col.art'), options: [['false', t('kan.art.unternehmen')], ['true', t('kan.art.haushalt')]], value: art },
    { key: 'client', label: t('kan.col.kunde'), tip: t('kan.col.kunde.tip'), sort: true, options: kunden.map((k) => [k, k]), value: (z) => z.client ?? t('kan.ohne_kunde') },
    { key: 'wartet', label: t('kan.col.wartet'), value: (z) => wartet(z).join(', ') || t('kan.nichts') },
    { key: 'frist', label: t('kan.frist'), value: (z) => (z.naechste_frist ? datum(z.naechste_frist.due_on) : t('kan.keine_frist')) },
  ])

  let reload = $state(0)
  let menu = $state<string | null>(null)
  function oeffnen(z: Z, pfad = z.kind === 'berater' && z.naechste_frist ? `/steuern/${z.naechste_frist.meldung}` : '/startseite') {
    menu = null
    wechseln(z.mandant_id)
    go(pfad)
  }

  // "Zugriff abgeben": confirmed by typing the Mandant's name
  let abgeben = $state<Z | null>(null)
  let frage = $state(false)
  let name = $state('')
  // "Kunde festlegen": the Inhaber's client label, one field
  let kunde = $state<Z | null>(null)
  let frageKunde = $state(false)
  let label = $state('')
  async function kundeSetzen() {
    await command('mandant.set_client', { client: label.trim() || null }, { mandant: kunde!.mandant_id })
    await laden()
    reload++
  }

  async function abgegeben() {
    const z = abgeben!
    await command('access.leave', {}, { mandant: z.mandant_id })
    toast(t('kan.abgegeben', { name: z.display_name }))
    await laden()
    reload++
  }
</script>

<svelte:window onpointerdown={(e) => menu && !(e.target as Element).closest('.zeilenmenu') && (menu = null)} onkeydown={(e) => e.key === 'Escape' && (menu = null)} />

<section class="page kanzlei">
  <div class="page-head">
    <div>
      <h1><span class="term" use:tip={t('kan.tip')}>{t('kan.titel')}</span></h1>
      <p class="quiet">{app.account?.display_name ?? app.account?.email}</p>
    </div>
    <a class="btn primary" href="#/konto/unternehmen/mandanten/neu"><Icon name="plus" size={16} />{t('kan.neu')}</a>
  </div>
  <Table label={t('kan.titel')} columns={cols} liste="mandant.overview" {reload}>
    {#snippet cell(z, c)}
      {#if c.key === 'display_name'}<strong>{z.display_name}</strong>
      {:else if c.key === 'household'}<span class="art"><Icon name={z.household ? 'start' : 'mandanten'} size={16} />{art(z)}</span>
      {:else if c.key === 'client'}{#if z.client}{z.client}{:else}<span class="quiet">{t('kan.ohne_kunde')}</span>{/if}
      {:else if c.key === 'wartet'}
        {@const w = wartet(z)}
        <span class="status" class:attn={w.length > 0}>{w[0] ?? t('kan.nichts')}</span>{#if w[1]}<br /><span class="small">{w[1]}</span>{/if}
      {:else if z.naechste_frist}<span>{datum(z.naechste_frist.due_on)}<br /><span class="small">{z.naechste_frist.name}</span></span>
      {:else}<span class="small">{t('kan.keine_frist')}</span>{/if}
    {/snippet}
    {#snippet actions(z)}
      <span class="zeilenmenu">
        <button type="button" class="btn" onclick={() => oeffnen(z)}>{t('kan.oeffnen')}<span class="sr"> {z.display_name}</span></button>
        {#if z.manages || z.kind === 'berater'}
          <button type="button" class="icon-btn" aria-haspopup="menu" aria-expanded={menu === z.mandant_id} aria-label={t('kan.menu', { name: z.display_name })} onclick={() => (menu = menu === z.mandant_id ? null : z.mandant_id)}><Icon name="punkte" size={18} /></button>
        {/if}
        {#if menu === z.mandant_id}
          <span class="menu-items" role="menu">
            <button type="button" role="menuitem" onclick={() => oeffnen(z)}>{t('kan.oeffnen')}</button>
            {#if z.manages}<button type="button" role="menuitem" onclick={() => oeffnen(z, '/konto/team')}>{t('kan.team')}</button>{/if}
            {#if z.kind === 'inhaber'}<button type="button" role="menuitem" onclick={() => ((menu = null), (kunde = z), (label = z.client ?? ''), (frageKunde = true))}>{t('kan.kunde')}</button>{/if}
            {#if z.kind === 'berater'}<button type="button" role="menuitem" class="weg" onclick={() => ((menu = null), (abgeben = z), (name = ''), (frage = true))}>{t('kan.abgeben')}</button>{/if}
          </span>
        {/if}
      </span>
    {/snippet}
  </Table>
</section>

<Confirm bind:open={frage} title={t('kan.abgeben.frage', { name: abgeben?.display_name ?? '' })} action={t('kan.abgeben')} disabled={name.trim() !== abgeben?.display_name} onconfirm={abgegeben}>
  <p>{t('kan.abgeben.zeile')}</p>
  <label class="field"><span>{t('kan.abgeben.tippen')}</span><input bind:value={name} autocomplete="off" placeholder={abgeben?.display_name} /></label>
</Confirm>

<Confirm bind:open={frageKunde} title={t('kan.kunde.frage', { name: kunde?.display_name ?? '' })} action={t('aktion.speichern')} onconfirm={kundeSetzen}>
  <p>{t('kan.kunde.zeile')}</p>
  <label class="field"><span>{t('kan.col.kunde')}</span><input bind:value={label} autocomplete="off" maxlength="100" list="kunden-bisher" /></label>
  <datalist id="kunden-bisher">{#each kunden as k (k)}<option value={k}></option>{/each}</datalist>
</Confirm>

<style>
  .kanzlei {
    max-width: 1160px;
  }
  .page-head {
    display: flex;
    flex-wrap: wrap;
    gap: var(--s3);
    align-items: flex-start;
    justify-content: space-between;
  }
  .art {
    display: inline-flex;
    align-items: center;
    gap: var(--s2);
  }
  .zeilenmenu {
    position: relative;
    display: inline-flex;
    align-items: center;
    gap: var(--s1);
  }
  .zeilenmenu .menu-items {
    top: calc(100% + 4px);
    min-width: 200px;
    z-index: 30;
  }
  .weg {
    color: var(--attn);
  }
</style>
