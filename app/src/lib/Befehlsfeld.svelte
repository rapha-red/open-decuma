<script lang="ts">
  // The one field of the Startseite (D-155, D-166): search in Vorgänge, Belege and Buchungen, open a
  // screen by its command, drop Belege on it. Paperclip and camera lead to the scanning view. The
  // open edition has no questions to a model; a quiet line says where those come from (D-011). A hosted
  // build says what its Tarif includes instead (`ErweiterungEinschub`, place `startseite.befehlsfeld`).
  import { MediaQuery } from 'svelte/reactivity'
  import { query, type Schemas } from './api'
  import { t } from './i18n.svelte'
  import { go } from './router.svelte'
  import { tip } from './tip'
  import { ablage, sucheZiel } from './startseite.svelte'
  import Icon from './Icon.svelte'
  import ErweiterungEinschub from './ErweiterungEinschub.svelte'
  import { app } from './app.svelte'

  const phone = new MediaQuery('max-width: 760px')
  type Treffer = { label: string; hinweis: string; href: string }
  const BEFEHLE = [
    ['eingang', '#/eingang'],
    ['scannen', '#/startseite/scannen'],
    ['erledigen', '#/startseite/erledigen'],
    ['rechnungen', '#/einnahmen/rechnungen'],
    ['fristen', '#/steuern/fristen'],
    ['meldungen', '#/steuern/meldungen'],
    ['auswertungen', '#/auswertungen/uebersicht'],
    ['verlauf', '#/verlauf'],
  ] as const

  let text = $state('')
  let ueber = $state(false)
  let gefunden = $state<Schemas['SucheAusgabe'] | null>(null)
  const frage = $derived(text.trim())

  // One search per pause in typing, from two characters; a late answer of an earlier text is dropped.
  $effect(() => {
    const f = frage
    gefunden = null
    if (f.length < 2) return
    const warte = setTimeout(() => query('search', { text: f, je_art: 2 }).then((x) => frage === f && (gefunden = x), () => {}), 250)
    return () => clearTimeout(warte)
  })

  const treffer = $derived.by<Treffer[]>(() => {
    const n = frage.toLowerCase()
    if (n.length < 1) return []
    const befehle = BEFEHLE.map(([k, href]) => ({ label: t(`cmd.c.${k}` as never), hinweis: t('cmd.befehl'), href })).filter((c) => c.label.toLowerCase().includes(n))
    const funde = (gefunden?.gruppen ?? []).flatMap((g) => g.treffer.map((x) => ({ label: x.zeile, hinweis: t(`su.g.${g.art}` as never), href: sucheZiel(x.href) })))
    return [...befehle, ...funde].slice(0, 6)
  })

  function absenden(e: Event) {
    e.preventDefault()
    if (treffer.length) return go(treffer[0].href.slice(1))
    if (frage.length >= 2) go('/suche/' + encodeURIComponent(frage))
  }
  function ablegen(e: DragEvent) {
    e.preventDefault()
    ueber = false
    ablage.dateien = [...(e.dataTransfer?.files ?? [])]
    go('/startseite/scannen')
  }
</script>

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
    <input id="befehl" type="search" bind:value={text} placeholder={t(phone.current ? 'cmd.ph.m' : 'cmd.ph')} autocomplete="off" use:tip={t('cmd.tip')} />
    <a class="icon-btn clip" href="#/startseite/scannen" aria-label={t('scan.titel')} use:tip={t('start.tab.scannen.tip')}>
      <svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M20 11.5l-8 8a5 5 0 0 1-7-7l9-9a3.5 3.5 0 0 1 5 5l-9 9a2 2 0 0 1-3-3l8-8" /></svg>
    </a>
    <a class="icon-btn cam" href="#/startseite/scannen" aria-label={t('scan.titel')} use:tip={t('start.tab.scannen.tip')}><Icon name="kamera" /></a>
    <button type="submit" class="icon-btn send" aria-label={t('cmd.suchen')}>
      <svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M20 6v6a2 2 0 0 1-2 2H5M9 10l-4 4 4 4" /></svg>
    </button>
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
  {#if app.links.gehostet}<ErweiterungEinschub ort="startseite.befehlsfeld" daten={{}} />{:else if !app.links.lesung}<p class="quiet small" data-testid="cmd-quiet">{t('cmd.quiet')}</p>{/if}
</div>

<style>
  .befehlsfeld {
    display: grid;
    gap: var(--s2);
    margin-top: var(--s5);
  }
  form {
    display: flex;
    align-items: center;
    gap: 2px;
    padding-right: var(--s1);
    border: var(--hairline);
    border-radius: var(--r);
    background: var(--bg);
  }
  form:hover {
    border-color: var(--ink-2);
  }
  form:focus-within {
    border-color: var(--accent);
    outline: var(--focus-ring);
  }
  form.ueber {
    border-style: dashed;
    border-color: var(--accent);
    background: var(--accent-soft);
  }
  /* [type] lifts it over the base rule of every input (border and padding) */
  form input[type='search'] {
    flex: 1;
    min-width: 0;
    min-height: 52px;
    padding: 0 var(--s4);
    border: 0;
    background: transparent;
    font-size: var(--fs-lg);
  }
  form input:focus {
    outline: none;
  }
  .send {
    background: var(--accent);
    color: var(--accent-ink);
  }
  .send:hover {
    background: var(--accent-hover);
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
  /* phone (D-166): the field is visible at once, the camera beside it is the largest control */
  @media (max-width: 760px) {
    .befehlsfeld {
      margin-top: var(--s4);
    }
    form {
      gap: var(--s2);
      padding: 0;
      border: 0;
      outline: none !important;
    }
    form input[type='search'] {
      min-height: 48px;
      padding: 0 var(--s3);
      border: var(--hairline);
      border-radius: 24px;
      font-size: 1rem; /* 16 px: no zoom on focus in iOS */
    }
    form input[type='search']:focus {
      border-color: var(--accent);
      outline: var(--focus-ring);
    }
    .clip {
      display: none;
    }
    .cam {
      order: 1;
      width: 48px;
      height: 48px;
      border: var(--hairline);
      border-radius: 50%;
      color: var(--accent);
    }
    .send {
      order: 2;
      width: 48px;
      height: 48px;
      border-radius: 50%;
    }
  }
</style>
