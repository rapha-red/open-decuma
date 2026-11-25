<script lang="ts">
  // One Frist in one line: the day, how far away, the mark about public holidays with its tooltip,
  // and, when the day is today or passed, the consequence in one line. Nothing is blocked.
  import { t, datum } from './i18n.svelte'
  import { tip } from './tip'
  import type { Key } from './strings'
  import type { Frist } from './steuern'

  let { frist, kurz = false, zahllast = true }: { frist: Frist; kurz?: boolean; zahllast?: boolean } = $props()
  const wann = $derived(frist.tage === 0 ? t('frist.heute') : frist.tage === 1 ? t('frist.morgen') : frist.tage > 0 ? t('frist.in_tagen', { n: frist.tage }) : t('frist.vor_tagen', { n: -frist.tage }))
  const verschoben = $derived(frist.verschoben.map((v) => v.feiertag ?? t(`frist.grund.${v.grund}` as Key)).join(', '))
</script>

<p class="frist" data-testid="frist">
  <span>{t('frist.faellig', { datum: datum(frist.abgabe_bis) })}</span>
  <span class="quiet">{wann}</span>
  {#if !kurz}
    {#if frist.dauerfristverlaengerung}<span class="quiet">· {t('frist.dfv')}</span>{/if}
    {#if verschoben}<span class="quiet">· {t('frist.verschoben', { grund: verschoben })}</span>{/if}
    {#if frist.schonfrist_bis}<button type="button" class="mark term" use:tip={t('frist.schonfrist.tip')} data-testid="schonfrist">{t('frist.schonfrist', { datum: datum(frist.schonfrist_bis) })}</button>{/if}
  {/if}
  {#if frist.feiertagspruefung === 'ohne_feiertagspruefung'}<button type="button" class="mark term" use:tip={frist.hinweis}>{t('frist.ohne_feiertage')}</button>{/if}
</p>
{#if frist.folge && !kurz}<p class="note attn folge">{(!zahllast && frist.folge_ohne_zahllast) || frist.folge}</p>{/if}

<style>
  .frist {
    display: flex;
    flex-wrap: wrap;
    gap: var(--s1) var(--s2);
    align-items: baseline;
    margin: var(--s1) 0 0;
  }
  .folge {
    margin-top: var(--s2);
  }
</style>
