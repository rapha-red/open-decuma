<script lang="ts">
  // Dokumente: every file the runs of a year stored (payroll_document.list), Entgeltbescheinigungen
  // and Lohnkonten, each the same file on every download; those of a corrected run marked as replaced.
  import { datei, query, type Schemas } from '../../lib/api'
  import { t, datum } from '../../lib/i18n.svelte'
  import type { Key } from '../../lib/strings'
  import { href, route } from '../../lib/router.svelte'
  import { speichern } from '../../lib/liste'
  import { heute } from '../../lib/mandant'
  import { monatName } from '../../lib/lohn'
  import Refusal from '../../lib/Refusal.svelte'
  import Icon from '../../lib/Icon.svelte'
  import { tip } from '../../lib/tip'

  const jahr = $derived(/^\d{4}$/.test(route.query.jahr ?? '') ? +route.query.jahr : +heute().slice(0, 4))
  let docs = $state<Schemas['PayrollDocument'][]>([])
  let error = $state<unknown>(null)
  let geladen = $state(false)
  const lesen = () =>
    query('payroll_document.list', { year: jahr }).then(
      (r) => ((docs = r.documents), (geladen = true)),
      (e) => ((error = e), (geladen = true)),
    )
  lesen()
  async function laden(d: Schemas['PayrollDocument']) {
    try {
      speichern(await datei(`/v1/files/${d.file.hash}`), d.file.file_name)
    } catch (e) {
      error = e
    }
  }
</script>

<nav class="monate" aria-label={t('lohn.d.jahr')}>
  <a class="icon-btn" href={href('/lohn/dokumente', { jahr: String(jahr - 1) })} aria-label={t('lohn.j.vorher')}><Icon name="links" /></a>
  <h2 data-testid="jahr">{jahr}</h2>
  <a class="icon-btn" href={href('/lohn/dokumente', { jahr: String(jahr + 1) })} aria-label={t('lohn.j.nachher')}><Icon name="right" /></a>
</nav>
<p class="small quiet">{t('lohn.d.zeile')}</p>
<Refusal {error} />
{#if geladen && !error}
  {#if docs.length}
    <div class="table">
      <table aria-label={t('lohn.tab.dokumente')}>
        <thead>
          <tr>
            <th scope="col">{t('lohn.d.was')}</th>
            <th scope="col">{t('lohn.d.wer')}</th>
            <th scope="col">{t('lohn.d.zeit')}</th>
            <th scope="col">{t('lohn.d.bis')}</th>
            <th scope="col">{t('lohn.pdf')}</th>
          </tr>
        </thead>
        <tbody>
          {#each docs as d (d.file.hash + d.run_month + d.kind + d.employee_id)}
            <tr class:ersetzt={d.replaced} data-testid="dokument">
              <td class="first">{t(`lohn.d.art.${d.kind}` as Key)}{#if d.replaced}{' '}<span class="status">{t('lohn.d.ersetzt')}</span>{:else if d.incomplete}{' '}<span class="status attn" use:tip={t('lohn.d.unvollstaendig.tip')}>{t('lohn.d.unvollstaendig')}</span>{/if}</td>
              <td data-label={t('lohn.d.wer')}>{d.name}</td>
              <td data-label={t('lohn.d.zeit')}>{d.period.length === 7 ? monatName(d.period) : d.period}</td>
              <td data-label={t('lohn.d.bis')}>{d.retain_until ? datum(d.retain_until) : '–'}</td>
              <td><button type="button" class="btn" onclick={() => laden(d)}><Icon name="runterladen" size={16} /> {t('lohn.pdf')}</button></td>
            </tr>
          {/each}
        </tbody>
      </table>
    </div>
  {:else}
    <p class="lead">{t('lohn.d.leer', { jahr })}</p>
  {/if}
{/if}

<style>
  .monate {
    display: flex;
    align-items: center;
    gap: var(--s3);
    margin-bottom: var(--s4);
  }
  .monate h2 {
    margin: 0;
    min-width: 6ch;
    text-align: center;
  }
  .ersetzt td {
    color: var(--ink-2);
  }
</style>
