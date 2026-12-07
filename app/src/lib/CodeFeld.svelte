<script lang="ts">
  // The code of the authenticator app in six single-digit fields under one label: a digit moves on,
  // Backspace on an empty field goes back, pasting or autofilling six digits fills all (lib/code.ts).
  // The label names the first field, so the whole code can also be typed or filled into it.
  import { t } from './i18n.svelte'
  import { eintragen, zurueck, type Code } from './code'

  let { id, value = $bindable(''), invalid = false, describedby }: { id: string; value?: string; invalid?: boolean; describedby?: string } = $props()
  let ziffern = $state(['', '', '', '', '', ''])
  const feld = (i: number) => document.getElementById(`${id}-${i}`) as HTMLInputElement | null
  // The form empties the code (another attempt, the recovery code): the fields follow.
  $effect(() => {
    if (value === '') ziffern = ['', '', '', '', '', '']
  })
  function setzen(c: Code) {
    ziffern = c.ziffern
    value = c.ziffern.join('')
    feld(c.fokus)?.focus()
  }
  function taste(i: number, e: KeyboardEvent) {
    const z = e.key === 'Backspace' ? zurueck(ziffern, i) : null
    if (z) (e.preventDefault(), setzen(z))
    else if (e.key === 'ArrowLeft' && i > 0) feld(i - 1)?.focus()
    else if (e.key === 'ArrowRight' && i < 5) feld(i + 1)?.focus()
  }
</script>

<div class="code-felder" role="group" aria-labelledby="{id}-label">
  {#each ziffern as z, i (i)}
    <input
      id="{id}-{i}"
      class="mono"
      inputmode="numeric"
      autocomplete={i ? 'off' : 'one-time-code'}
      value={z}
      required
      aria-label={t('code.ziffer', { n: i + 1 })}
      aria-invalid={invalid || undefined}
      aria-describedby={describedby}
      oninput={(e) => {
        const el = e.currentTarget
        setzen(eintragen(ziffern, i, el.value))
        el.value = ziffern[i]
      }}
      onkeydown={(e) => taste(i, e)}
      onpaste={(e) => (e.preventDefault(), setzen(eintragen(ziffern, 0, e.clipboardData?.getData('text') ?? '')))}
      onfocus={(e) => e.currentTarget.select()}
    />
  {/each}
</div>

<style>
  .code-felder {
    display: grid;
    grid-template-columns: repeat(6, 48px);
    gap: var(--s2);
  }
  .code-felder input {
    width: 100%;
    height: 56px;
    padding: 0;
    text-align: center;
    font-size: var(--fs-xl);
  }
  @media (max-width: 400px) {
    .code-felder {
      grid-template-columns: repeat(6, minmax(0, 1fr));
    }
  }
</style>
