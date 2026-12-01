<script lang="ts">
  // The answers given for an issuer whose Belege name no time of the supply: each applies to the
  // issuer's later Belege until it is revoked here (issuer_answer.revoke). Hidden while there is none.
  import { command, query, type Schemas } from '../lib/api'
  import { t, datum } from '../lib/i18n.svelte'
  import type { Key } from '../lib/strings'
  import { toast } from '../lib/toast.svelte'
  import Refusal from '../lib/Refusal.svelte'

  let rows = $state<Schemas['IssuerAnswer'][]>([])
  let error = $state<unknown>(null)
  let busy = $state(false)
  const laden = () => query('issuer_answer.list', {}).then((r) => (rows = r.rows), () => {})
  laden()
  async function widerrufen(question_id: string) {
    error = null
    busy = true
    try {
      await command('issuer_answer.revoke', { question_id })
      toast(t('aussteller.widerrufen.ok'))
      await laden()
    } catch (e) {
      error = e
    }
    busy = false
  }
</script>

{#if rows.length || error}
  <section class="antworten" data-testid="issuer-answers">
    <h2 class="section-title">{t('aussteller.titel')}</h2>
    <p class="quiet">{t('aussteller.text')}</p>
    <Refusal {error} />
    <ul class="plain rows">
      {#each rows as r (r.question_id)}
        <li class="row static">
          <span>
            <strong>{r.issuer ?? t('aussteller.ohne_name')}</strong>: {t(`aussteller.antwort.${r.answer}` as Key)}
            <span class="quiet">· {datum(r.answered_at)}{#if r.revoked_at}{' · '}{t('aussteller.widerrufen_am', { tag: datum(r.revoked_at) })}{/if}</span>
          </span>
          {#if !r.revoked_at}
            <button type="button" class="link-btn" disabled={busy} onclick={() => widerrufen(r.question_id)}>{t('aussteller.widerrufen')}</button>
          {/if}
        </li>
      {/each}
    </ul>
  </section>
{/if}

<style>
  .antworten {
    margin-top: var(--s6);
  }
  .row {
    gap: var(--s3);
    flex-wrap: wrap;
  }
</style>
