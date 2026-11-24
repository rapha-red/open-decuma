<script lang="ts">
  // The one confirmation dialog for steps that cannot be taken back: a question that names the
  // object, the consequence, "Abbrechen" and the action. A refusal stays in the dialog.
  import type { Snippet } from 'svelte'
  import { t } from './i18n.svelte'
  import Passwort from './Passwort.svelte'
  import Refusal from './Refusal.svelte'

  let {
    open = $bindable(false),
    title,
    action,
    passwort = false,
    disabled = false,
    children,
    onconfirm,
  }: { open: boolean; title: string; action: string; passwort?: boolean; disabled?: boolean; children?: Snippet; onconfirm: (passwort: string) => Promise<unknown> } = $props()

  const id = $props.id()
  let dialog: HTMLDialogElement
  let pw = $state('')
  let error = $state<unknown>(null)
  let busy = $state(false)

  $effect(() => {
    if (open && !dialog.open) {
      pw = ''
      error = null
      dialog.showModal()
    } else if (!open && dialog.open) dialog.close()
  })

  async function submit(e: SubmitEvent) {
    e.preventDefault()
    busy = true
    error = null
    try {
      await onconfirm(pw)
      open = false
    } catch (err) {
      error = err
    } finally {
      busy = false
    }
  }
</script>

<dialog class="confirm" bind:this={dialog} aria-labelledby={`${id}-title`} onclose={() => (open = false)}>
  <form onsubmit={submit}>
    <h2 id={`${id}-title`}>{title}</h2>
    {#if children}{@render children()}{/if}
    {#if passwort}
      <Passwort id={`${id}-pw`} label={t('feld.passwort')} bind:value={pw} autocomplete="current-password" invalid={!!error} />
    {/if}
    <Refusal {error} />
    <div class="actions">
      <button type="button" class="btn" onclick={() => (open = false)}>{t('aktion.abbrechen')}</button>
      <button type="submit" class="btn primary" disabled={busy || disabled}>{action}</button>
    </div>
  </form>
</dialog>
