<script lang="ts">
  // The Mandant picker of the sidebar and of Mehr (#63): a field that filters as one types (name,
  // Kunde or Art), the Mandanten under their Kunde with the icon of their kind, the current one
  // ticked; arrow keys move, Enter opens, Escape closes. Below: "Alle Mandanten" and "Mandant
  // anlegen". Switching keeps the section where that makes sense; the screen is rebuilt, so nothing
  // of the Mandant left behind stays visible. No saved filters, no bulk actions.
  import { tick } from 'svelte'
  import { app, wechseln, betriebWechseln, alleMandanten } from '../lib/app.svelte'
  import { liste } from '../lib/liste'
  import { t } from '../lib/i18n.svelte'
  import { go, route } from '../lib/router.svelte'
  import { tip } from '../lib/tip'
  import Icon, { type IconName } from '../lib/Icon.svelte'

  let { id }: { id: string } = $props()
  let offen = $state(false)
  let q = $state('')
  let aktiv = $state(0)
  let feld = $state<HTMLInputElement>()
  let wurzel = $state<HTMLElement>()
  /** The households among the Mandanten (mandant.list does not say the kind), asked on opening. */
  let haushalte = $state(new Set<string>())

  /** `kopf`: a Kunde heading above the entry; '' a separator line. */
  type Eintrag = { key: string; label: string; icon: IconName; kopf?: string; jetzt?: boolean; run: () => void }
  const eintraege = $derived.by((): Eintrag[] => {
    const n = q.trim().toLowerCase()
    const passt = (...s: string[]) => !n || s.some((x) => x.toLowerCase().includes(n))
    const art = (mid: string) => t(haushalte.has(mid) ? 'kan.art.haushalt' : 'kan.art.unternehmen')
    // Kunden in order, those without one last; headings only once some Mandant has a Kunde
    const mitKunde = app.mandanten.some((m) => m.client)
    const ms = app.mandanten
      .filter((m) => passt(m.display_name, m.client ?? '', art(m.mandant_id)))
      .sort((a, b) => +!a.client - +!b.client || (a.client ?? '').localeCompare(b.client ?? '') || a.display_name.localeCompare(b.display_name))
    const list: Eintrag[] = ms.map((m, i) => ({
      key: m.mandant_id,
      label: m.display_name,
      icon: haushalte.has(m.mandant_id) ? 'start' : 'mandanten',
      kopf: mitKunde && (i === 0 || m.client !== ms[i - 1].client) ? (m.client ?? t('kan.ohne_kunde')) : undefined,
      jetzt: m.mandant_id === app.mandant?.mandant_id,
      run: () => {
        wechseln(m.mandant_id)
        if (route.path.startsWith('/kanzlei')) go('/startseite')
      },
    }))
    const extra: Eintrag[] = []
    if (alleMandanten() && passt(t('kan.titel'))) extra.push({ key: 'alle', label: t('kan.titel'), icon: 'mehr', run: () => go('/kanzlei') })
    if (passt(t('mandant.create'))) extra.push({ key: 'neu', label: t('mandant.create'), icon: 'plus', run: () => wechseln('neu') })
    if (list.length && extra.length) extra[0].kopf = ''
    return [...list, ...extra]
  })

  async function auf() {
    q = ''
    offen = true
    aktiv = Math.max(0, eintraege.findIndex((e) => e.jetzt))
    liste<{ mandant_id: string }>('mandant.overview', { filter: { household: 'true' }, pro: 500 }).then((p) => (haushalte = new Set(p.rows.map((r) => r.mandant_id))), () => {})
    await tick()
    feld?.focus()
  }
  function waehle(e: Eintrag) {
    offen = false
    e.run()
  }
  async function taste(e: KeyboardEvent) {
    const n = eintraege.length
    if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
      e.preventDefault()
      if (n) aktiv = (aktiv + (e.key === 'ArrowDown' ? 1 : n - 1)) % n
      await tick()
      wurzel?.querySelector('.aktiv')?.scrollIntoView({ block: 'nearest' })
    } else if (e.key === 'Enter') {
      e.preventDefault()
      if (eintraege[aktiv]) waehle(eintraege[aktiv])
    } else if (e.key === 'Escape') {
      e.preventDefault()
      offen = false
      document.getElementById(id)?.focus()
    }
  }
</script>

<svelte:window onpointerdown={(e) => offen && !wurzel?.contains(e.target as Node) && (offen = false)} />

<!-- Tab out of the field closes the list; a click in the list keeps the focus in the field. -->
<div class="mandant picker" bind:this={wurzel} onfocusout={(e) => offen && !wurzel?.contains(e.relatedTarget as Node) && (offen = false)}>
  <button class="knopf" {id} type="button" aria-haspopup="listbox" aria-expanded={offen} onclick={() => (offen ? (offen = false) : auf())} use:tip={offen ? undefined : t('mandant.tip')}>
    <span class="sr">{t('mandant.label')}: </span><span class="name">{app.mandant?.display_name ?? t('mandant.keiner')}</span><Icon name="down" size={14} />
  </button>
  {#if offen}
    <div class="pop">
      <label class="suche">
        <Icon name="suche" size={16} />
        <span class="sr">{t('wahl.suchen')}</span>
        <input
          bind:this={feld}
          bind:value={q}
          oninput={() => (aktiv = 0)}
          onkeydown={taste}
          placeholder={t('wahl.suchen')}
          autocomplete="off"
          role="combobox"
          aria-expanded="true"
          aria-controls={id + '-liste'}
          aria-autocomplete="list"
          aria-activedescendant={eintraege[aktiv] ? `${id}-o-${eintraege[aktiv].key}` : undefined}
        />
      </label>
      <ul class="liste" id={id + '-liste'} role="listbox" aria-label={t('mandant.label')} onmousedown={(e) => e.preventDefault()}>
        {#each eintraege as e, i (e.key)}
          {#if e.kopf !== undefined}<li class="kopf" role="presentation">{e.kopf}</li>{/if}
          <li id={`${id}-o-${e.key}`} role="option" tabindex="-1" aria-selected={!!e.jetzt} class:aktiv={i === aktiv} onpointermove={() => (aktiv = i)} onclick={() => waehle(e)} onkeydown={() => {}}>
            <Icon name={e.icon} size={16} /><span class="name">{e.label}</span>{#if e.jetzt}<Icon name="check" size={16} />{/if}
          </li>
        {:else}
          <li class="leer" role="presentation">{t('wahl.keiner', { q })}</li>
        {/each}
      </ul>
    </div>
  {/if}
</div>
<!-- A natürliche Person with several Betriebe: one Journal per Betrieb, so the shell switches between them (R-F-09). -->
{#if app.betrieb && app.info}
  <div class="mandant">
    <select id={id + '-betrieb'} aria-label={t('bt.label')} value={app.betrieb} use:tip={t('bt.tip')} onchange={(e) => betriebWechseln(e.currentTarget.value)}>
      {#each app.info.betriebe as b (b.id)}<option value={b.id}>{b.name}</option>{/each}
    </select>
  </div>
{/if}

<style>
  .picker {
    position: relative;
  }
  .knopf {
    display: flex;
    align-items: center;
    gap: var(--s2);
    width: 100%;
    min-height: 36px;
    padding: 7px 9px 7px 10px;
    border: 1px solid var(--line);
    border-radius: var(--r);
    background: var(--bg);
    font: inherit;
    font-weight: var(--fw-semibold);
    font-size: var(--fs-sm);
    color: var(--ink);
    text-align: left;
    cursor: pointer;
  }
  .knopf:hover {
    border-color: var(--ink-2);
  }
  .name {
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  /* wider than the sidebar, over the page */
  .pop {
    position: absolute;
    top: calc(100% + 4px);
    left: 0;
    z-index: 60;
    width: max(100%, 320px);
    border: 1px solid var(--line);
    border-radius: var(--r);
    background: var(--bg);
    box-shadow: 0 8px 28px rgb(20 23 26 / 0.14);
  }
  .suche {
    display: flex;
    align-items: center;
    gap: var(--s2);
    padding: 0 var(--s3);
    border-bottom: 1px solid var(--line);
    color: var(--ink-2);
  }
  .suche input {
    flex: 1;
    min-width: 0;
    min-height: 40px;
    border: 0;
    outline: 0;
    background: transparent;
    font: inherit;
    font-size: var(--fs-sm);
    color: var(--ink);
  }
  .liste {
    max-height: min(420px, 60vh);
    overflow-y: auto;
    margin: 0;
    padding: var(--s1) 0;
    list-style: none;
  }
  .kopf {
    padding: var(--s2) var(--s3) 2px;
    font-size: var(--fs-xs);
    font-weight: var(--fw-semibold);
    color: var(--ink-2);
  }
  .kopf:empty {
    padding: 0;
    margin: var(--s1) 0;
    border-top: 1px solid var(--line);
  }
  [role='option'] {
    display: flex;
    align-items: center;
    gap: var(--s2);
    min-height: 34px;
    padding: 0 var(--s3);
    font-size: var(--fs-sm);
    cursor: pointer;
  }
  [role='option'] :global(svg) {
    flex: none;
    color: var(--ink-2);
  }
  [role='option'][aria-selected='true'] {
    font-weight: var(--fw-semibold);
  }
  .aktiv {
    background: var(--chrome);
  }
  .leer {
    padding: var(--s3);
    font-size: var(--fs-sm);
    color: var(--ink-2);
  }
  @media (max-width: 760px) {
    .knopf {
      min-height: 48px;
      font-size: 1rem;
    }
    .pop {
      width: 100%;
    }
    .suche input {
      min-height: 48px;
      font-size: 1rem;
    }
    [role='option'] {
      min-height: 44px;
      font-size: 1rem;
    }
  }
</style>
