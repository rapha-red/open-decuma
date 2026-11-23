<script lang="ts">
  import { toastState, dismiss } from './toast.svelte'
  import { t } from './i18n.svelte'
  import { tip } from './tip'
</script>

<div class="toast-region" role="status" aria-live="polite">
  {#if toastState.text}
    <div class="toast">
      <span>{toastState.text}</span>
      {#if toastState.undo}
        <button
          type="button"
          class="link-btn"
          use:tip={t('toast.rueckgaengig.tip')}
          onclick={() => {
            toastState.undo?.()
            dismiss()
          }}>{t('toast.rueckgaengig')}</button
        >
      {/if}
    </div>
  {/if}
</div>
