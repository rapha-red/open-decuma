<script lang="ts">
  // Phone: what the bottom bar does not reach, as one grouped list: the Mandant switch, Bücher,
  // "Auf einen Blick" (Zu erledigen, Benachrichtigungen, Verlauf), Ansicht and Konto.
  import { app, privat, setProfi, verwaltet, inhaber, zaehler, alleMandanten } from '../lib/app.svelte'
  import { t, lang } from '../lib/i18n.svelte'
  import Icon, { isIconName, type IconName } from '../lib/Icon.svelte'
  import Mandantwahl from './Mandantwahl.svelte'
  import { siehtLohn } from '../lib/lohn'
  import { offenGesamt } from '../lib/startseite.svelte'

  // icon: a name of the app's set, 'uhr', or the path data an extension's entry brings
  type Zeile = [href: string, label: string, icon: IconName | 'uhr' | string | null, n?: number]
  const buecher = $derived<Zeile[]>([
    ...(privat() ? [] : ([
      ['#/einnahmen', t('nav.einnahmen'), 'einnahmen'],
      ['#/ausgaben', t('nav.ausgaben'), 'ausgaben'],
    ] as Zeile[])),
    ['#/belege', t('nav.belege'), 'belege'],
    ...(privat() ? [] : ([['#/auswertungen', t('nav.auswertungen'), 'auswertungen']] as Zeile[])),
    ...(!privat() && siehtLohn() ? ([['#/lohn', t('nav.lohn'), 'lohn']] as Zeile[]) : []),
  ])
  const blick = $derived<Zeile[]>([
    ...(privat() ? [] : ([['#/startseite/erledigen', t('start.tab.erledigen'), 'erledigen', offenGesamt()]] as Zeile[])),
    ['#/benachrichtigungen', t('nt.titel'), 'glocke', zaehler.glocke],
    // the entries of an extension (`Seite.ort` `navigation`)
    ...(privat() ? [] : app.seiten.filter((p) => p.ort === 'navigation' && !p.unten).map((p) => ['#/' + p.pfad, p.titel[lang()], p.icon ?? 'right', app.seitenZaehler[p.pfad]] as Zeile)),
    ...(privat() ? [] : ([['#/verlauf', t('start.verlauf'), 'uhr']] as Zeile[])),
  ])
  const konto = $derived<Zeile[]>([
    ...(verwaltet()
      ? ([
          ['#/konto/unternehmen', app.mandant?.mandantenart === 'natuerliche_person' ? t('konto.tab.privat') : t('konto.tab.unternehmen'), null],
          // the section of Unternehmen, the Inhaber's (R11)
          ...(inhaber() ? ([['#/konto/team', t('konto.tab.team'), null]] as Zeile[]) : []),
          ['#/konto/automatisierung', t('konto.tab.automatisierung'), null],
          ['#/konto/automatisierung/schnittstellen', t('schnittstellen.titel'), null],
        ] as Zeile[])
      : []),
    // the Konto pages of an extension (a hosted build's Tarif), the Inhaber's like the tab
    ...(inhaber() ? app.seiten.filter((p) => p.ort === 'konto' && p.pfad.startsWith('konto/')).map((p) => ['#/' + p.pfad, p.titel[lang()], null] as Zeile) : []),
    ['#/konto/du', t('konto.tab.du'), null],
    // the entries of an extension below Konto (`Seite.unten`)
    ...app.seiten.filter((p) => p.ort === 'navigation' && p.unten).map((p) => ['#/' + p.pfad, p.titel[lang()], null] as Zeile),
  ])
  const gruppen = $derived<[string, Zeile[]][]>([
    // first, as at the top of the sidebar
    ['', alleMandanten() ? [['#/kanzlei', t('nav.kanzlei'), 'mandanten']] : []],
    [t('mehr.buecher'), buecher],
    [t('mehr.blick'), blick],
    [t('nav.konto'), konto],
  ])
</script>

<section class="page mehr">
  <h1>{t('nav.mehr')}</h1>
  <div class="du-arbeitest">
    <p class="label">{t('mehr.du_arbeitest')}</p>
    <Mandantwahl id="mandant-mehr" />
  </div>
  {#each gruppen as [titel, zeilen] (titel)}
    {#if zeilen.length}
      {#if titel}<h2 class="list-head">{titel}</h2>{/if}
      <ul class="rows mehr-liste">
        {#each zeilen as [href, label, icon, n] (href)}
          <li>
            <a class="row" {href}>
              <span class="row-label">{#if icon === 'uhr'}<svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M12 21a9 9 0 1 0 0-18 9 9 0 0 0 0 18zM12 7v5l3 2" /></svg>{:else if icon && isIconName(icon)}<Icon name={icon} size={20} />{:else if icon}<Icon d={icon} size={20} />{/if}{label}</span>
              {#if n}<span class="count attn">{n}</span>{/if}
              <Icon name="right" size={16} />
            </a>
          </li>
        {/each}
      </ul>
    {/if}
  {/each}
  {#if !privat()}
    <h2 class="list-head">{t('mehr.ansicht')}</h2>
    <ul class="rows">
      <li><label class="row switch"><span class="row-label">{t('profi.label')}</span><input type="checkbox" role="switch" checked={app.profi} onchange={(e) => setProfi(e.currentTarget.checked)} /></label></li>
    </ul>
  {/if}
</section>

<style>
  .du-arbeitest {
    display: grid;
    gap: var(--s1);
    margin-bottom: var(--s5);
  }
  .du-arbeitest .label {
    margin: 0;
  }
  .du-arbeitest :global(select) {
    min-height: 48px;
    font-size: 1rem;
  }
  /* rows of one thumb: 52 px, a 20 px icon, bold labels */
  .mehr-liste .row {
    display: flex;
    align-items: center;
    gap: var(--s3);
    min-height: 52px;
  }
  .mehr-liste .row-label {
    display: flex;
    align-items: center;
    gap: var(--s3);
    flex: 1;
    color: var(--ink);
    font-size: var(--fs-md);
    font-weight: var(--fw-semibold);
  }
  .mehr-liste .row-label :global(svg) {
    color: var(--ink-2);
  }
  .mehr-liste .row > :global(svg:last-child) {
    color: var(--dot);
  }
  .mehr-liste .count {
    margin-left: 0;
  }
</style>
