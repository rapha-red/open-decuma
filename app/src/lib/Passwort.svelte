<script lang="ts">
  // A password field with a plain eye control. With `regel` the two requirements stand under it
  // and turn to "erfüllt" while typing; the Command enforces the rule, the field only mirrors it.
  import { t } from './i18n.svelte'
  import Icon from './Icon.svelte'

  let {
    id,
    label,
    value = $bindable(''),
    autocomplete,
    regel = false,
    invalid = false,
    describedby,
  }: { id: string; label: string; value: string; autocomplete: 'current-password' | 'new-password'; regel?: boolean; invalid?: boolean; describedby?: string } = $props()

  let zeigen = $state(false)
  const lang = $derived(value.length >= 12)
  const sonder = $derived(/[^\p{L}\p{N}]/u.test(value))
</script>

<div class="field">
  <label for={id}>{label}</label>
  <div class="pw">
    <input
      {id}
      type={zeigen ? 'text' : 'password'}
      bind:value
      {autocomplete}
      required
      aria-invalid={invalid || undefined}
      aria-describedby={[regel ? `${id}-regel` : '', describedby ?? ''].join(' ').trim() || undefined}
    />
    <button type="button" class="icon-btn eye" aria-label={t('passwort.zeigen')} aria-pressed={zeigen} onclick={() => (zeigen = !zeigen)}>
      <Icon name={zeigen ? 'eyeoff' : 'eye'} size={18} />
    </button>
  </div>
  {#if regel}
    <ul class="regel" id={`${id}-regel`}>
      <li class:ok={lang}><Icon name={lang ? 'check' : 'ring'} size={16} />{t('passwort.regel.laenge')}{#if lang}<span class="quiet">, {t('passwort.erfuellt')}</span>{/if}</li>
      <li class:ok={sonder}><Icon name={sonder ? 'check' : 'ring'} size={16} />{t('passwort.regel.sonder')}{#if sonder}<span class="quiet">, {t('passwort.erfuellt')}</span>{/if}</li>
    </ul>
  {/if}
</div>
