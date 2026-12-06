<script lang="ts">
  // The Mandant's context (master_data.set context): one quiet textarea that grows with the text,
  // a one-line hint, and a counter only near the limit. Used in the onboarding and in Konto.
  import { t } from './i18n.svelte'

  let { value = $bindable(''), privat = false, optional = false, id = 'f-context' }: { value: string; privat?: boolean; optional?: boolean; id?: string } = $props()
  const MAX = 1000
</script>

<div class="field kontext">
  <label for={id}>{t(privat ? 'kontext.privat' : 'kontext.firma')}{#if optional} <span class="quiet">{t('kontext.optional')}</span>{/if}</label>
  <textarea {id} bind:value rows="2" maxlength={MAX} placeholder={t(privat ? 'kontext.platzhalter.privat' : 'kontext.platzhalter.firma')} aria-describedby={`${id}-hint`}></textarea>
  <p id={`${id}-hint`} class="quiet small">{t('kontext.hinweis')}{#if value.length >= 800}<span class="zaehler"> {value.length} / {MAX}</span>{/if}</p>
</div>

<style>
  textarea {
    width: 100%;
    box-sizing: border-box;
    field-sizing: content;
    min-height: calc(2lh + 2 * var(--s2));
    max-height: calc(6lh + 2 * var(--s2));
    padding: var(--s2) var(--s3);
    border: var(--hairline);
    border-radius: var(--r);
    background: var(--bg);
    color: var(--ink);
    font: inherit;
    resize: vertical;
  }
  p {
    margin: 0;
  }
  .zaehler {
    float: right;
  }
</style>
