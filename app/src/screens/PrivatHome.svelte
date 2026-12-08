<script lang="ts">
  // Home of a household: where the installation provides a conversation (the extension's
  // `startseite` page, which brings its own list of chats), it stands in the middle and the panel
  // "Deine Erklärung <Jahr>" beside it; below 1100 px the panel is a bar above the conversation that
  // shows the estimate and opens the panel. Without an extension the home is the panel with
  // "Angaben prüfen". Every figure is the instance's, from tax_return.get as on the Ergebnis.
  import { MediaQuery } from 'svelte/reactivity'
  import { t, lang } from '../lib/i18n.svelte'
  import { app, startseiteSeite } from '../lib/app.svelte'
  import { tip } from '../lib/tip'
  import type { Key } from '../lib/strings'
  import { est, laden, eur, naechster, meldungenLesen, pfad, vorname, ERGEBNIS, JAHR, schritteVon, erledigt, type EstMeldung } from '../lib/est.svelte'
  import ErweiterungSeite from '../lib/ErweiterungSeite.svelte'
  import Icon from '../lib/Icon.svelte'
  import Naechster from '../lib/Naechster.svelte'
  import Refusal from '../lib/Refusal.svelte'
  import EstZurueck from '../lib/EstZurueck.svelte'

  let ms = $state<EstMeldung[]>([])
  const lesen = () => laden().then((e) => e && meldungenLesen(e).then((x) => (ms = x), () => {}))
  lesen()
  // An extension that changed the Erklärung (a Command through its `call`) dispatches the window
  // event `decuma-tax-return`: the estimate and the steps are read again, without a reload.
  $effect(() => {
    window.addEventListener('decuma-tax-return', lesen)
    return () => window.removeEventListener('decuma-tax-return', lesen)
  })
  const e = $derived(est.e)
  const chat = $derived(startseiteSeite())
  const schmal = new MediaQuery('max-width: 1100px')
  let auf = $state(false)

  const n = $derived(e ? naechster(e, ms, t as never) : null)
  /** Counted as the interview's step bar counts: its steps, ticked alike. */
  const schritte = $derived(schritteVon(e))
  const fertig = $derived(schritte.filter((x) => erledigt(e, x)).length)
  const offen = $derived(schritte.filter((x) => !erledigt(e, x)))
  const belegeFehlen = $derived([...new Set(e?.belege.filter((b) => !b.da).map((b) => b.kind) ?? [])])
  // After the Freigabe (or with nothing left to do) the next step says what follows, not what is missing.
  const nachFreigabe = $derived(ms.some((m) => m.state === 'freigegeben' || m.state === 'uebermittelt'))
  // Only a refund or an additional payment is a figure; with nothing to estimate yet (direction
  // `null`, e.g. no income entered) the panel shows the instance's sentence, never "0,00 €".
  const betrag = $derived(e?.einfach.amount == null || e.einfach.direction === 'null' ? null : eur(String(e.einfach.amount).replace('-', '')))
  const name = $derived(app.account?.display_name?.split(' ')[0])
</script>

{#snippet erklaerung(kopf: boolean)}
  {#if e && n}
    {#if kopf}<h2>{t('pp.titel', { jahr: JAHR })}</h2>{/if}
    <p class="small quiet">{e.persons.map((p) => vorname(p.name)).join(' & ')} · {t(`es.art.${e.selected}` as Key)}</p>
    {#if app.info?.betriebe.length}
      <p class="small" data-testid="hh-betriebe"><span class="term" use:tip={t('bt.tip')}>{t('bt.zeile', { namen: app.info.betriebe.map((b) => b.name).join(', ') })}</span> · <a href="#/konto/unternehmen/betriebe">{t('bt.alle')}</a></p>
    {/if}
    <div class="block">
      {#if betrag === null}<EstZurueck {e} />
      {:else}
        <p class="small"><span class="term" use:tip={t('es.schaetzung.tip')}>{t(e.einfach.direction === 'nachzahlung' ? 'pp.nachzahlung' : 'pp.erstattung')}</span></p>
        <p class="hero" data-testid="panel-schaetzung">{betrag}</p>
      {/if}
    </div>
    <p class="small" data-testid="est-frist"><strong>{t('pp.frist')}</strong> <span class:attn={e.frist.lage !== 'offen'} class="term" use:tip={e.frist.fall}>{e.frist.text}</span></p>
    <div class="block">
      <div class="progress" role="progressbar" aria-valuemin="0" aria-valuemax={schritte.length} aria-valuenow={fertig} aria-label={t('es.fortschritt', { n: fertig, m: schritte.length })}><span style="width:{(fertig / schritte.length) * 100}%"></span></div>
      <p class="small">{t('es.fortschritt', { n: fertig, m: schritte.length })}</p>
    </div>
    {#if nachFreigabe || (!offen.length && !belegeFehlen.length)}
      <Naechster text={n.text} action={n.action} href={n.href} attn={n.attn} />
    {:else}
      <div class="block">
        <h3 class="small">{t('pp.fehlt')}</h3>
        <ul class="small fehlt">
          {#each offen as x (x)}<li><a href={pfad(x)}>{t(`es.s.${x}` as Key)}</a></li>{/each}
          {#each belegeFehlen as k (k)}<li><a href="#/belege">{k}</a></li>{/each}
        </ul>
      </div>
    {/if}
    <p class="links">
      <a class={chat ? '' : 'btn primary'} href={pfad('personen')}>{t('et.pruefen')}</a>
      <a class={chat ? '' : 'btn'} href={ERGEBNIS}>{t('pp.ergebnis')}</a>
    </p>
  {:else if !est.error}
    <p class="quiet" role="status">{t('au.laedt')}</p>
  {/if}
{/snippet}

{#if chat}
  <div class="home">
    <h1 class="sr">{chat.titel[lang()]}</h1>
    <section class="gespraech">
      <Refusal error={est.error} />
      {#if schmal.current}
        <div class="bar">
          <button type="button" class="kurz" onclick={() => (auf = !auf)} aria-expanded={auf} aria-controls="pp-panel">
            <span><strong>{t('pp.titel', { jahr: JAHR })}</strong><br /><span class="small" data-testid="bar-schaetzung">{#if e && betrag !== null}{t(e.einfach.direction === 'nachzahlung' ? 'pp.nachzahlung' : 'pp.erstattung')}: <strong>{betrag}</strong>{' · '}{/if}{fertig}/{schritte.length}</span></span>
            <Icon name={auf ? 'up' : 'down'} size={16} />
          </button>
          {#if auf}<div class="panel" id="pp-panel">{@render erklaerung(false)}</div>{/if}
        </div>
      {/if}
      <ErweiterungSeite />
    </section>
    {#if !schmal.current}<aside class="panel" aria-label={t('pp.titel', { jahr: JAHR })}>{@render erklaerung(true)}</aside>{/if}
  </div>
{:else}
  <section class="page start">
    <div class="page-head"><h1>{name ? t('start.gruss', { name }) : t('start.gruss.ohne')}</h1></div>
    <Refusal error={est.error} />
    <div class="panel einzeln">{@render erklaerung(true)}</div>
  </section>
{/if}

<style>
  .home {
    display: grid;
    grid-template-columns: minmax(0, 1fr) 300px;
    min-height: calc(100dvh - 64px);
  }
  .gespraech {
    min-width: 0;
  }
  aside.panel {
    position: sticky;
    top: 0;
    align-self: start;
    max-height: 100dvh;
    overflow: auto;
    border-left: var(--hairline);
    padding: var(--s5) var(--s4);
  }
  .panel {
    display: grid;
    gap: var(--s3);
    align-content: start;
  }
  .panel h2,
  .panel h3,
  .panel p {
    margin: 0;
  }
  .panel h2 {
    font-size: var(--fs-md);
  }
  .einzeln {
    max-width: 520px;
  }
  .block {
    display: grid;
    gap: var(--s1);
  }
  .hero {
    font-size: var(--fs-hero);
    font-weight: var(--fw-bold);
    line-height: 1.2;
  }
  .attn {
    color: var(--attn, inherit);
    font-weight: var(--fw-semibold);
  }
  .progress {
    height: 6px;
    border-radius: 3px;
    background: var(--line);
  }
  .progress span {
    display: block;
    height: 100%;
    border-radius: 3px;
    background: var(--accent);
  }
  .fehlt {
    margin: 0;
    padding-left: var(--s4);
  }
  .links {
    display: flex;
    flex-wrap: wrap;
    gap: var(--s2) var(--s4);
    padding-top: var(--s3);
    border-top: var(--hairline);
  }
  .bar {
    position: sticky;
    top: 0;
    z-index: 2;
    background: var(--chrome);
    border-bottom: var(--hairline);
  }
  .kurz {
    display: flex;
    width: 100%;
    justify-content: space-between;
    align-items: center;
    gap: var(--s2);
    min-height: 44px;
    padding: var(--s2) var(--s4);
    border: 0;
    background: none;
    color: inherit;
    font: inherit;
    text-align: left;
    cursor: pointer;
  }
  .bar .panel {
    max-height: 60dvh;
    overflow: auto;
    padding: 0 var(--s4) var(--s4);
  }
  @media (max-width: 1100px) {
    .home {
      grid-template-columns: minmax(0, 1fr);
    }
  }
</style>
