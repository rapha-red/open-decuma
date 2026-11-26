<script lang="ts">
  // Startseite of a household: one "Nächster Schritt" at every state, the Frist in one line, the
  // progress of the interview, the estimate with one plain sentence and "Wie wird das gerechnet?",
  // what is still to do, the Hinweise and the Belege.
  import { t } from '../lib/i18n.svelte'
  import { app } from '../lib/app.svelte'
  import { tip } from '../lib/tip'
  import type { Key } from '../lib/strings'
  import { est, laden, eur, naechster, meldungenLesen, pfad, ERGEBNIS, SCHRITTE, type EstMeldung } from '../lib/est.svelte'
  import Naechster from '../lib/Naechster.svelte'
  import Refusal from '../lib/Refusal.svelte'
  import EstHinweise from '../lib/EstHinweise.svelte'
  import EstZurueck from '../lib/EstZurueck.svelte'

  let ms = $state<EstMeldung[]>([])
  laden().then((e) => e && meldungenLesen(e).then((x) => (ms = x), () => {}))
  const e = $derived(est.e)
  const n = $derived(e ? naechster(e, ms, t as never) : null)
  const fertig = $derived(e ? e.abschnitte.filter((a) => a.erledigt).length : 0)
  const zuTun = $derived(e?.abschnitte.filter((a) => !a.erledigt) ?? [])
  const fehlt = $derived(e?.belege.filter((b) => !b.da) ?? [])
  const ziel = (a: string) => ((SCHRITTE as readonly string[]).includes(a) ? pfad(a) : '#/privat/est/anlagen')
</script>

<Refusal error={est.error} />
{#if app.info?.betriebe.length}
  <p class="small" data-testid="hh-betriebe"><span class="term" use:tip={t('bt.tip')}>{t('bt.zeile', { namen: app.info.betriebe.map((b) => b.bezeichnung).join(', ') })}</span> · <a href="#/konto/unternehmen/betriebe">{t('bt.alle')}</a></p>
{/if}
{#if e && n}
  <Naechster text={n.text} action={n.action} href={n.href} attn={n.attn} />
  <section class="est">
    <div class="links">
      <h2>{t('pv.title')}</h2>
      <p class="quiet" data-testid="est-frist"><span class:attn={e.frist.lage !== 'offen'} class="term" use:tip={e.frist.fall}>{e.frist.text}</span></p>
      <div class="progress" role="progressbar" aria-valuemin="0" aria-valuemax={e.abschnitte.length} aria-valuenow={fertig} aria-label={t('es.fortschritt', { n: fertig, m: e.abschnitte.length })}><span style="width:{(fertig / e.abschnitte.length) * 100}%"></span></div>
      <p class="small">{t('es.fortschritt', { n: fertig, m: e.abschnitte.length })}</p>
      <p class="actions">
        {#if n.attn || n.href !== ERGEBNIS}<a class="btn primary" href={n.href}>{t('es.weiter.machen')}</a>{/if}
        <a class="btn" class:primary={n.href === ERGEBNIS && !n.attn} href={ERGEBNIS}>{t('es.ergebnis.open')}</a>
      </p>
    </div>
    <div class="schaetzung">
      <p class="label"><span class="term" use:tip={t('es.schaetzung.tip')}>{t(e.einfach.richtung === 'nachzahlung' ? 'es.nachzahlung' : 'es.erstattung')}</span></p>
{#if e.einfach.betrag === null || e.einfach.betrag === undefined}<EstZurueck {e} />{:else}      <p class="hero" data-testid="schaetzung">{eur(String(e.einfach.betrag).replace('-', ''))}</p>
      <p class="small">{e.einfach.satz} {e.schaetzung}.</p>{/if}
      <details class="wie">
        <summary class="small">{t('es.wie')}</summary>
        <dl>{#each e.einfach.zeilen as z (z.label)}<div><dt>{z.label}</dt><dd class="num">{eur(z.betrag)}</dd></div>{/each}</dl>
      </details>
    </div>
  </section>

  <section class="block">
    <h2 class="label"><span>{t('es.zutun')}</span><span>{zuTun.length}</span></h2>
    {#if zuTun.length}
      <ul class="plain liste">{#each zuTun as a (a.abschnitt)}<li><span>{t(`es.s.${a.abschnitt}` as Key)}</span><a class="btn" href={ziel(a.abschnitt)}>{t('es.oeffnen')}</a></li>{/each}</ul>
    {:else}<p class="small quiet">{t('es.zutun.leer')}</p>{/if}
  </section>

  <EstHinweise {e} />

  <section class="block">
    <h2 class="label"><span>{t('eb.title')}</span><span>{t('eb.stand', { n: e.belege.length - fehlt.length, m: e.belege.length })}</span></h2>
    <ul class="plain liste">
      {#each fehlt.slice(0, 3) as b (b.angabe_id)}<li><span>{t('eb.fehlt', { was: b.art })}</span><a class="btn" href="#/belege">{t('eb.hoch')}</a></li>{/each}
      <li><span class="quiet">{e.belege_hinweis}</span><a class="btn" href="#/belege">{t('eb.alle')}</a></li>
    </ul>
  </section>
  <section class="block">
    <h2 class="label"><span>{t('anl.titel')}</span></h2>
    <ul class="plain liste"><li><span>{t('anl.kurz')}</span><a class="btn" href="#/privat/est/anlagen">{t('es.ansehen')}</a></li></ul>
  </section>
{:else if !est.error}
  <p class="quiet" role="status">{t('au.laedt')}</p>
{/if}

<style>
  .est {
    display: grid;
    grid-template-columns: minmax(0, 1.3fr) minmax(0, 1fr);
    gap: var(--s6);
    padding: var(--s4) 0;
    border-top: var(--hairline);
    margin-top: var(--s4);
  }
  .est h2,
  .est p {
    margin: 0 0 var(--s2);
  }
  .schaetzung {
    text-align: right;
    max-width: 44ch;
  }
  .est .actions {
    justify-content: flex-start;
  }
  .est .actions .btn {
    min-height: 48px;
    padding-inline: var(--s5);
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
  .wie {
    text-align: left;
  }
  .wie summary {
    cursor: pointer;
  }
  .wie dl > div {
    display: flex;
    justify-content: space-between;
    gap: var(--s3);
    padding: var(--s2) 0;
    border-bottom: var(--hairline);
  }
  .wie dd {
    margin: 0;
  }
  .progress {
    height: 6px;
    border-radius: 3px;
    background: var(--line);
    max-width: 520px;
    margin: var(--s2) 0;
  }
  .progress span {
    display: block;
    height: 100%;
    border-radius: 3px;
    background: var(--accent);
  }
  .plain {
    list-style: none;
    margin: 0;
    padding: 0;
  }
  .liste li {
    display: flex;
    flex-wrap: wrap;
    gap: var(--s2) var(--s4);
    justify-content: space-between;
    align-items: center;
    padding: var(--s2) 0;
    border-bottom: var(--hairline);
  }
  .block {
    margin-top: var(--s5);
  }
  .label {
    display: flex;
    justify-content: space-between;
    gap: var(--s3);
    font-size: var(--fs-md);
    margin: 0 0 var(--s2);
  }
  @media (max-width: 760px) {
    .est {
      grid-template-columns: minmax(0, 1fr);
    }
    .schaetzung {
      order: -1;
      text-align: left;
    }
  }
</style>
