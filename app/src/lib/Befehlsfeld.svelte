<script lang="ts">
  // The composer of the Startseite: the search of the shell (#238: pages and functions, Belege,
  // invoices, contacts, Buchungen, Wissen) in one field, Belege dropped on it go to the scanning view. Below
  // the field "+" (every further tool in a menu), three quick actions and send. The open edition promises no
  // model feature (ADR 0049); a hosted build may say what its Tarif includes (`ErweiterungEinschub`, place
  // `startseite.befehlsfeld`), and an extension's `startseite` page takes the composer's place (ADR 0063).
  import { MediaQuery } from 'svelte/reactivity'
  import { query, type Schemas } from './api'
  import { t } from './i18n.svelte'
  import { go } from './router.svelte'
  import { tip } from './tip'
  import { ablage, sucheZiel, offenGesamt } from './startseite.svelte'
  import Icon, { type IconName } from './Icon.svelte'
  import ErweiterungEinschub from './ErweiterungEinschub.svelte'
  import { app } from './app.svelte'

  const phone = new MediaQuery('max-width: 760px')
  type Treffer = { label: string; hinweis: string; href: string }

  let text = $state('')
  let ueber = $state(false)
  let gefunden = $state<Schemas['SucheAusgabe'] | null>(null)
  const frage = $derived(text.trim())

  // One search per pause in typing, from two characters; a late answer of an earlier text is dropped.
  $effect(() => {
    const f = frage
    gefunden = null
    if (f.length < 2) return
    const warte = setTimeout(() => query('search', { text: f, je_art: 3 }).then((x) => frage === f && (gefunden = x), () => {}), 250)
    return () => clearTimeout(warte)
  })

  // The same query as the overlay; a section of Wissen only with a published address.
  const treffer = $derived.by<Treffer[]>(() =>
    (gefunden?.groups ?? [])
      .flatMap((g) =>
        g.hits.map((x) => ({
          label: x.zeile,
          hinweis: x.command ? t('su.funktion') : t(`su.g.${g.kind}` as never),
          href: x.kind === 'knowledge' ? (/^https?:\/\//.test(x.href) ? x.href : '') : sucheZiel(x.href),
        })),
      )
      .filter((x) => x.href)
      .slice(0, 6),
  )

  function absenden(e: Event) {
    e.preventDefault()
    if (treffer.length && treffer[0].href.startsWith('#')) return go(treffer[0].href.slice(1))
    if (frage.length >= 2) go('/suche/' + encodeURIComponent(frage))
  }
  // At most three quick actions; every further tool behind "+" (Scannen and Zu erledigen also in the top line).
  const SCHNELL: [IconName, string, string][] = [
    ['einnahmen', 'start.q.rechnung', '#/einnahmen/rechnungen/neu'],
    ['hochladen', 'start.q.hochladen', '#/startseite/scannen'],
    ['belege', 'start.q.zuordnen', '#/eingang'],
  ]
  const MENUE: [IconName, string, string][] = [
    ['erledigen', 'start.tab.erledigen', '#/startseite/erledigen'],
    ['kamera', 'start.tab.scannen', '#/startseite/scannen'],
    ['eingang', 'start.m.import', '#/eingang/import'],
    ['steuern', 'start.m.meldungen', '#/steuern/meldungen'],
    ['glocke', 'start.m.fristen', '#/steuern/fristen'],
    ['ring', 'start.verlauf', '#/verlauf'],
    ['suche', 'start.m.suche', '#/suche'],
  ]
  let menue = $state(false)
  let plus = $state<HTMLButtonElement>()
  let liste = $state<HTMLElement>()
  const eintraege = () => [...(liste?.querySelectorAll<HTMLElement>('[role=menuitem]') ?? [])]
  function umschalten() {
    menue = !menue
    if (menue) queueMicrotask(() => eintraege()[0]?.focus())
  }
  function schliessen(zurueck = true) {
    menue = false
    if (zurueck) plus?.focus()
  }
  function menueTaste(e: KeyboardEvent) {
    const alle = eintraege()
    const i = alle.indexOf(document.activeElement as HTMLElement)
    if (e.key === 'Escape') return (e.preventDefault(), schliessen())
    if (e.key === 'Tab') return schliessen(false)
    const n = e.key === 'ArrowDown' ? i + 1 : e.key === 'ArrowUp' ? i - 1 : e.key === 'Home' ? 0 : e.key === 'End' ? -1 : null
    if (n === null) return
    e.preventDefault()
    alle.at(n % alle.length)?.focus()
  }

  function ablegen(e: DragEvent) {
    e.preventDefault()
    ueber = false
    ablage.dateien = [...(e.dataTransfer?.files ?? [])]
    go('/startseite/scannen')
  }
</script>

<svelte:window onpointerdown={(e) => menue && !(e.target as Element).closest('.plus') && schliessen(false)} />

<div class="befehlsfeld">
  <form
    class:ueber
    role="search"
    onsubmit={absenden}
    ondragover={(e) => (e.preventDefault(), (ueber = true))}
    ondragleave={() => (ueber = false)}
    ondrop={ablegen}
  >
    <label class="sr" for="befehl">{t('cmd.label')}</label>
    <input id="befehl" type="search" bind:value={text} placeholder={t(phone.current ? 'cmd.ph.m' : 'cmd.ph')} autocomplete="off" />
    <div class="leiste">
      <div class="plus">
        <button type="button" class="icon-btn" bind:this={plus} onclick={umschalten} aria-haspopup="menu" aria-expanded={menue} aria-controls="start-menue" aria-label={t('start.plus')} use:tip={t('start.plus')}><Icon name="plus" /></button>
        {#if menue}
          <ul id="start-menue" class="menue" role="menu" aria-label={t('start.plus')} bind:this={liste} onkeydown={menueTaste}>
            {#each MENUE as [icon, k, href] (k)}
              {@const n = href === '#/startseite/erledigen' ? offenGesamt() : 0}
              <li role="none"><a role="menuitem" {href} onclick={() => schliessen(false)}><Icon name={icon} size={16} /><span>{t(k as never)}</span>{#if n}<span class="count">{n}</span>{/if}</a></li>
            {/each}
          </ul>
        {/if}
      </div>
      {#each SCHNELL as [icon, k, href] (k)}
        <a class="schnell" {href} aria-label={t(k as never)}><Icon name={icon} size={16} /><span>{t(k as never)}</span></a>
      {/each}
      <span class="luecke"></span>
      <button type="submit" class="icon-btn send" class:leer={frage.length < 2} aria-label={t('cmd.suchen')}>
        <svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M20 6v6a2 2 0 0 1-2 2H5M9 10l-4 4 4 4" /></svg>
      </button>
    </div>
  </form>
  {#if ueber}
    <p class="quiet small">{t('cmd.ablegen')}</p>
  {:else if treffer.length}
    <ul class="treffer" data-testid="befehl-treffer">
      {#each treffer as x, i (x.href + x.label)}
        <li><a class:oben={i === 0} href={x.href}><span>{x.label}</span><span class="quiet small">{x.hinweis}</span></a></li>
      {/each}
    </ul>
  {/if}
  {#if frage.length >= 2}<p class="small"><a href={'#/suche/' + encodeURIComponent(frage)}>{t('cmd.alle', { q: frage })}</a></p>{/if}
  {#if app.links.gehostet}<ErweiterungEinschub ort="startseite.befehlsfeld" daten={{}} />{/if}
</div>

<style>
  .befehlsfeld {
    display: grid;
    gap: var(--s2);
    container-type: inline-size;
  }
  form {
    display: grid;
    gap: var(--s1);
    padding: var(--s2);
    border: var(--hairline);
    border-radius: var(--r);
    background: var(--bg);
    box-shadow: 0 8px 28px rgb(10 92 90 / 0.08);
  }
  form:hover {
    border-color: var(--ink-2);
  }
  form:focus-within {
    border-color: var(--accent);
  }
  form.ueber {
    border-style: dashed;
    border-color: var(--accent);
    background: var(--accent-soft);
  }
  /* [type] lifts it over the base rule of every input (border and padding) */
  form input[type='search'] {
    min-width: 0;
    min-height: 52px;
    padding: 0 var(--s2);
    border: 0;
    background: transparent;
    font-size: var(--fs-lg);
  }
  form input:focus {
    outline: none;
  }
  .leiste {
    display: flex;
    align-items: center;
    gap: var(--s1);
  }
  .luecke {
    flex: 1;
  }
  .schnell {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    min-height: 36px;
    padding: 0 var(--s2);
    border-radius: var(--r);
    color: var(--ink);
    font-size: var(--fs-sm);
    font-weight: var(--fw-semibold);
    text-decoration: none;
    white-space: nowrap;
  }
  .schnell:hover {
    background: var(--chrome);
  }
  .schnell :global(svg) {
    color: var(--ink-2);
  }
  /* narrow: the quick actions keep their icons; the words stay their accessible names */
  @container (max-width: 520px) {
    .schnell span {
      display: none;
    }
    .schnell {
      min-width: 44px;
      min-height: 44px;
      justify-content: center;
    }
  }
  .send {
    background: var(--accent);
    color: var(--accent-ink);
  }
  .send:hover {
    background: var(--accent-hover);
  }
  .send.leer {
    background: var(--line);
    color: var(--bg);
  }
  .plus {
    position: relative;
  }
  .menue {
    position: absolute;
    z-index: 20;
    left: 0;
    top: calc(100% + 6px);
    min-width: 260px;
    margin: 0;
    padding: var(--s1);
    list-style: none;
    border: var(--hairline);
    border-radius: var(--r);
    background: var(--bg);
    box-shadow: 0 8px 24px rgb(20 23 26 / 0.08);
  }
  .menue a {
    display: flex;
    align-items: center;
    gap: var(--s3);
    min-height: 40px;
    padding: 0 var(--s3);
    border-radius: var(--r);
    color: var(--ink);
    font-size: var(--fs-sm);
    font-weight: var(--fw-semibold);
    text-decoration: none;
  }
  .menue a span:first-of-type {
    flex: 1;
  }
  .menue a:hover,
  .menue a:focus-visible {
    background: var(--chrome);
    outline: none;
  }
  .treffer {
    list-style: none;
    padding: 0;
    margin: 0;
    border: var(--hairline);
    border-radius: var(--r);
    overflow: hidden;
  }
  .treffer li + li {
    border-top: var(--hairline);
  }
  .treffer a {
    display: flex;
    justify-content: space-between;
    gap: var(--s4);
    padding: var(--s2) var(--s4);
    text-decoration: none;
    color: var(--ink);
  }
  .treffer a:hover,
  .treffer a.oben {
    background: var(--chrome);
  }
  @media (max-width: 760px) {
    form input[type='search'] {
      min-height: 48px;
      font-size: 1rem; /* 16 px: no zoom on focus in iOS */
    }
    .menue {
      min-width: min(300px, calc(100vw - 32px));
    }
  }
</style>
