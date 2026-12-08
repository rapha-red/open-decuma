<script lang="ts">
  // The document beside the fields: its pages, zoom, "Original ansehen" (a new tab) and the download
  // icon. Pictures are shown; a PDF is a tile, since the instance embeds no foreign viewer.
  import { t } from './i18n.svelte'
  import { ansehen, bild, original } from './buch'
  import { tip } from './tip'
  import Icon from './Icon.svelte'
  import Refusal from './Refusal.svelte'

  let { seiten, name }: { seiten: { hash: string; media_type: string }[]; name: string } = $props()
  let i = $state(0)
  let gross = $state(false)
  let src = $state<string | null>(null)
  let error = $state<unknown>(null)
  const seite = $derived(seiten[Math.min(i, seiten.length - 1)])
  $effect(() => {
    src = null
    if (seite) bild(seite).then((s) => (src = s), (e) => (error = e))
  })
</script>

<figure class="dokument" aria-label={t('dokument.label')}>
  {#if seite}
    {#if src}
      <button type="button" class="zoom" class:gross aria-pressed={gross} onclick={() => (gross = !gross)} aria-label={t('dokument.zoom')}><img {src} alt={t('scan.seite', { n: i + 1 })} /></button>
    {:else}
      <div class="pdf"><Icon name="belege" size={40} /><span>{seite.media_type === 'application/pdf' ? 'PDF' : seite.media_type}</span></div>
    {/if}
    <figcaption>
      {#if seiten.length > 1}
        <span class="actions left">
          {#each seiten as _, j (j)}<button type="button" class="btn" aria-pressed={i === j} onclick={() => (i = j)}>{t('scan.seite', { n: j + 1 })}</button>{/each}
        </span>
      {/if}
      <span class="original">
        <button type="button" class="link-btn" onclick={() => ansehen(seite).catch((e) => (error = e))}>{t('dokument.ansehen')}</button>
        <button type="button" class="icon-btn" aria-label={t('dokument.original')} use:tip={t('dokument.original')} onclick={() => original(seite, `${name}-${i + 1}`).catch((e) => (error = e))}><Icon name="runterladen" size={16} /></button>
      </span>
    </figcaption>
  {:else}
    <p class="quiet">{t('dokument.keins')}</p>
  {/if}
  <Refusal {error} />
</figure>

<style>
  .original {
    display: inline-flex;
    align-items: center;
    gap: var(--s2);
    font-size: var(--fs-xs);
  }
</style>
