<script lang="ts">
  // Who declares and to whom, as the Meldungsstand holds and hashes it (only where the way `eric` is).
  import { t } from './i18n.svelte'

  let { stand, zm = false, warnings = [] }: { stand: unknown; zm?: boolean; warnings?: { code: string; text: string }[] } = $props()
  // The name does not go into the data set: said before the Freigabe, not only at the transmission.
  const passt = $derived(warnings.find((w) => w.code === 'declarant_name'))
  const d = $derived((stand as { declarant?: { name: string | null; short_name?: string | null; street: string | null; postal_code: string | null; city: string | null; steuernummer?: string | null; recipient: { number: string; name: string | null } | null } } | undefined)?.declarant)
  const adresse = $derived(d ? [d.street, [d.postal_code, d.city].filter(Boolean).join(' ')].filter(Boolean).join(', ') : '')
</script>

{#if d}
  <section data-testid="absender">
    <h2 class="label"><span>{t(zm ? 'fr.absender.zm' : 'fr.absender')}</span></h2>
    <dl class="facts">
      <div class="fact"><dt>{t('fr.absender.name')}</dt><dd>{d.name ?? t('fr.absender.fehlt')}</dd></div>
      {#if d.short_name}<div class="fact"><dt>{t('fr.absender.kurz')}</dt><dd>{d.short_name}</dd></div>{/if}
      <div class="fact"><dt>{t('fr.absender.adresse')}</dt><dd>{adresse || t('fr.absender.fehlt')}</dd></div>
      {#if zm}
        <div class="fact"><dt>{t('zm.ust_idnr')}</dt><dd class="mono">{(stand as { ust_idnr?: string | null }).ust_idnr ?? t('fr.absender.fehlt')}</dd></div>
      {:else}
        <div class="fact"><dt>{t('fr.absender.nummer')}</dt><dd class="mono">{d.steuernummer ?? t('fr.absender.fehlt')}</dd></div>
      {/if}
      <div class="fact"><dt>{t(zm ? 'fr.absender.empfaenger' : 'fr.absender.amt')}</dt><dd>{d.recipient ? [d.recipient.name, d.recipient.number].filter(Boolean).join(', ') : t('fr.absender.fehlt')}</dd></div>
    </dl>
    {#if passt}<p class="attn" data-testid="absender-name"><a href="#/konto/unternehmen/firma">{t('fr.absender.passt', { text: passt.text })}</a></p>{/if}
  </section>
{/if}

<style>
  .label {
    margin: 0 0 var(--s2);
    padding-bottom: var(--s2);
    border-bottom: var(--hairline);
    font-size: var(--fs-md);
    font-weight: var(--fw-semibold);
  }
</style>
