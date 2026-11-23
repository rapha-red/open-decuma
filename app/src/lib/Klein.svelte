<script lang="ts">
  // The Kleinunternehmer status of the year and its consequences, as the instance derives them from
  // the knowledge-base document (`kleinunternehmer.status`): the company card, the questionnaire and
  // Steuern show the same text. Shown only for a Kleinunternehmer, after a change, or with an open
  // Rückfrage about the limit. `kurz` shows the status line and the Voranmeldung consequence only.
  import { query, type Schemas } from './api'
  import { t, datum } from './i18n.svelte'
  import { geld } from './buch'
  import type { Key } from './strings'

  let { kurz = false, immer = false }: { kurz?: boolean; immer?: boolean } = $props()
  let st = $state<Schemas['KleinunternehmerStatus'] | null>(null)
  query('kleinunternehmer.status', {}).then((r) => (st = r), () => {})
  const zeigen = $derived(!!st && (immer || st.kleinunternehmer || !!st.wechsel || !!st.rueckfrage))
  // The Voranmeldung consequence is the one that names § 18 Abs. 4a UStG.
  const folgen = $derived(kurz ? (st?.folgen.filter((f) => f.norm.includes('18 Abs. 4a')) ?? []) : (st?.folgen ?? []))
</script>

{#if st && zeigen}
  <section class="klein" aria-labelledby="klein-h" data-testid="kleinunternehmer">
    <h3 id="klein-h">
      {#if st.kleinunternehmer}{t('klein.ja', { jahr: st.jahr })}{:else if st.wechsel}{t(`klein.wechsel.${st.wechsel.grund}` as Key, { datum: datum(st.wechsel.datum) })}{:else}{t('klein.nein', { jahr: st.jahr })}{/if}
    </h3>
    {#if st.rueckfrage && st.rueckfrage.zustand === 'offen'}
      <p class="naechster attn"><span><span class="label">{t('naechster.label')}</span> {st.rueckfrage.frage} <a href="#/eingang?f.zustand=rueckfrage">{t('klein.rueckfrage')}</a></span></p>
    {/if}
    {#if !kurz}
      <dl class="facts">
        <div class="fact"><dt>{t('klein.gesamtumsatz', { jahr: st.jahr })}</dt><dd data-testid="gesamtumsatz">{t('klein.von', { betrag: geld(st.gesamtumsatz.betrag), grenze: geld(st.gesamtumsatz.grenze) })}</dd></div>
        <div class="fact"><dt>{t('klein.vorjahr', { jahr: st.vorjahr.jahr })}</dt><dd>{t('klein.von', { betrag: geld(st.vorjahr.betrag), grenze: geld(st.vorjahr.grenze) })}</dd></div>
        {#if st.verzicht}<div class="fact"><dt>{t('klein.verzicht')}</dt><dd>{t('klein.verzicht.wert', { ab: st.verzicht.ab_jahr, widerruf: st.verzicht.widerruf_ab_jahr })}</dd></div>{/if}
      </dl>
      <p class="quiet small">{t(st.gesamtumsatz.grenze_art === 'gruendungsjahr' ? 'klein.grenze.gruendung' : 'klein.grenze.laufend', { warnung: geld(st.gesamtumsatz.warnung_ab) })} <a href={st.grenzen.quelle_url} rel="noreferrer" target="_blank">{t('klein.quelle', { datum: datum(st.grenzen.abgerufen_am) })}</a></p>
    {/if}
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
