<script lang="ts">
  // Kostenstellen of the Mandant below their report: create one, archive one (it stays in the
  // reports; new lines cannot name it), delete one no Buchungszeile names.
  import { command, query } from '../lib/api'
  import { t, datum } from '../lib/i18n.svelte'
  import { toast } from '../lib/toast.svelte'
  import Refusal from '../lib/Refusal.svelte'

  type K = { kostenstelle_id: string; nummer: string; bezeichnung: string; angelegt_am: string; archiviert_am?: string | null }
  let liste = $state<K[]>([])
  let error = $state<unknown>(null)
  const f = $state({ nummer: '', bezeichnung: '' })
  const laden = () => query('kostenstelle.liste', { pro_seite: 100 }).then((r) => (liste = r.zeilen as K[]), (e) => (error = e))
  laden()
  async function tun(fn: () => Promise<unknown>, text: string) {
    error = null
    try {
      await fn()
      toast(text)
      await laden()
    } catch (e) {
      error = e
    }
  }
  function anlegen(e: SubmitEvent) {
    e.preventDefault()
    tun(() => command('kostenstelle.anlegen', { nummer: f.nummer.trim(), bezeichnung: f.bezeichnung.trim() }).then(() => ((f.nummer = ''), (f.bezeichnung = ''))), t('kst.angelegt'))
  }
</script>

<section class="kst">
  <h2>{t('kst.verwalten')}</h2>
  <Refusal {error} />
  {#if liste.length}
    <ul class="plain rows">
      {#each liste as k (k.kostenstelle_id)}
        <li class="row static">
          <span><span class="mono">{k.nummer}</span> {k.bezeichnung}{#if k.archiviert_am} <span class="quiet">· {t('kst.archiviert_am', { date: datum(k.archiviert_am) })}</span>{/if}</span>
          {#if !k.archiviert_am}
            <span class="actions">
              <button type="button" class="link-btn" onclick={() => tun(() => command('kostenstelle.archivieren', { kostenstelle_id: k.kostenstelle_id }), t('kst.archiviert.toast'))}>{t('kst.archivieren')}</button>
              <button type="button" class="link-btn" onclick={() => tun(() => command('kostenstelle.loeschen', { kostenstelle_id: k.kostenstelle_id }), t('kst.geloescht'))}>{t('kst.loeschen')}</button>
            </span>
          {/if}
        </li>
      {/each}
    </ul>
  {/if}
  <form class="neu" onsubmit={anlegen}>
    <label class="field"><span>{t('kst.nummer')}</span><input bind:value={f.nummer} required /></label>
    <label class="field"><span>{t('kst.bezeichnung')}</span><input bind:value={f.bezeichnung} required /></label>
    <button class="btn">{t('kst.anlegen')}</button>
  </form>
</section>

<style>
  .kst {
    margin-top: var(--s6);
  }
  .neu {
    display: flex;
    flex-wrap: wrap;
    gap: var(--s3);
    align-items: flex-end;
    margin-top: var(--s3);
  }
</style>
