<script lang="ts">
  // The Kleinunternehmer status of the year and its consequences, as the instance derives them from
  // the knowledge-base document (`kleinunternehmer.status`): the company card, the questionnaire and
  // Steuern show the same text. Shown only for a Kleinunternehmer, after a change, or with an open
  // Rückfrage about the limit. `kurz` shows the status line and the Voranmeldung consequence only.
  import { query, type Schemas } from './api'
  import { t, datum } from './i18n.svelte'
  import { geld } from './buch'
  import KuAdvance from './KuAdvance.svelte'
  import type { Key } from './strings'

  let { kurz = false, immer = false }: { kurz?: boolean; immer?: boolean } = $props()
  let st = $state<Schemas['KleinunternehmerStatus'] | null>(null)
  const laden = () => query('kleinunternehmer.status', {}).then((r) => (st = r), () => {})
  laden()
  const zeigen = $derived(!!st && (immer || st.kleinunternehmer || !!st.wechsel || !!st.question))
  // The Voranmeldung consequence is the one that names § 18 Abs. 4a UStG.
  const folgen = $derived(kurz ? (st?.folgen.filter((f) => f.norm.includes('18 Abs. 4a')) ?? []) : (st?.folgen ?? []))
</script>

{#if st && zeigen}
  <section class="klein" aria-labelledby="klein-h" data-testid="kleinunternehmer">
    <h3 id="klein-h">
      {#if st.kleinunternehmer}{t('klein.ja', { jahr: st.year })}{:else if st.wechsel}{t(`klein.wechsel.${st.wechsel.reason}` as Key, { datum: datum(st.wechsel.date) })}{:else}{t('klein.nein', { jahr: st.year })}{/if}
    </h3>
    {#if st.question && st.question.state === 'offen'}
      <p class="naechster attn"><span><span class="label">{t('naechster.label')}</span> {st.question.question} <a href="#/eingang?f.state=rueckfrage">{t('klein.rueckfrage')}</a></span></p>
    {/if}
    {#if !kurz}
      <dl class="facts">
        <div class="fact"><dt>{t('klein.gesamtumsatz', { jahr: st.year })}</dt><dd data-testid="gesamtumsatz">{t('klein.von', { betrag: geld(st.gesamtumsatz.amount), grenze: geld(st.gesamtumsatz.grenze) })}</dd></div>
        <div class="fact"><dt>{t('klein.vorjahr', { jahr: st.prior_year.year })}</dt><dd>{t('klein.von', { betrag: geld(st.prior_year.amount), grenze: geld(st.prior_year.grenze) })}</dd></div>
        {#if st.verzicht}<div class="fact"><dt>{t('klein.verzicht')}</dt><dd>{t('klein.verzicht.wert', { ab: st.verzicht.from_year, widerruf: st.verzicht.widerruf_ab_jahr })}</dd></div>{/if}
      </dl>
      <p class="quiet small">{t(st.gesamtumsatz.grenze_art === 'gruendungsjahr' ? 'klein.grenze.gruendung' : 'klein.grenze.laufend', { warnung: geld(st.gesamtumsatz.warning_from) })} <a href={st.grenzen.quelle_url} rel="noreferrer" target="_blank">{t('klein.quelle', { datum: datum(st.grenzen.abgerufen_am) })}</a></p>
    {/if}
    {#if !kurz}{#each st.advances as a (a.payment_id + a.supplied_on)}<KuAdvance {a} fertig={laden} />{/each}{/if}
    {#if st.kleinunternehmer}
      <ul class="plain folgen">
        {#each folgen as f (f.norm)}<li>{f.text} <span class="quiet small">({f.norm})</span></li>{/each}
      </ul>
    {/if}
  </section>
{/if}

<style>
  .klein {
    margin: var(--s4) 0;
  }
  .folgen li {
    margin-bottom: var(--s2);
  }
</style>
