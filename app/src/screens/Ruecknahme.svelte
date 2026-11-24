<script lang="ts">
  // The Rücknahme of a paused Regel (Work 1b, processes 6a): the preview is a query and changes
  // nothing. It shows what is reversed (count, sum, the Voranmeldungszeiträume touched), what is
  // skipped with the reason per group, and what is only listed; a Begründung is required; the one
  // button runs the Command bound to the preview's hash. No undo.
  import { command, query, type QueryResult } from '../lib/api'
  import { t } from '../lib/i18n.svelte'
  import { go } from '../lib/router.svelte'
  import { geld } from '../lib/buch'
  import { toast } from '../lib/toast.svelte'
  import type { Key } from '../lib/strings'
  import Sheet from '../lib/Sheet.svelte'
  import Refusal from '../lib/Refusal.svelte'
  import Warnungen from '../lib/Warnungen.svelte'

  let {
    regel,
    vorschau,
    close,
    fertig,
  }: { regel: QueryResult<'regel.lesen'>; vorschau: QueryResult<'regel.ruecknahme_vorschau'>; close: string; fertig: () => void } = $props()
  // Transmitted periods are included one by one; the preview is fetched again for the selection.
  let fest = $state<string[]>([])
  let neu = $state<QueryResult<'regel.ruecknahme_vorschau'> | null>(null)
  const v = $derived(neu ?? vorschau)
  async function einbeziehen(meldung: string, an: boolean) {
    fest = an ? [...fest, meldung] : fest.filter((m) => m !== meldung)
    error = null
    try {
      neu = await query('regel.ruecknahme_vorschau', { regel_id: regel.regel_id, auswahl: { festgeschrieben: fest } })
    } catch (err) {
      error = err
    }
  }
  let grund = $state('')
  let error = $state<unknown>(null)
  let busy = $state(false)
  const n = (a: string) => v.nicht_ruecknehmbar.filter((x) => x.art === a).length
  // Sent by this Regel: Rechnungen (issued by a series or sent) and Mahnungen, as the prototype counts them.
  const verschickt = (p: string) => v.nicht_ruecknehmbar.filter((x) => x.art !== 'stammdaten' && x.command.startsWith(p)).length
  /** The change of the Zahllast of a period when its Buchungen are reversed: Vorsteuer back, Umsatzsteuer off. */
  function zahllast(z: { umsatzsteuer: string | number; vorsteuer: string | number }) {
    const d = Math.round((Number(z.vorsteuer) - Number(z.umsatzsteuer)) * 100) / 100
    return d === 0 ? t('rn.z.gleich') : t(d > 0 ? 'rn.z.steigt' : 'rn.z.sinkt', { betrag: geld(String(Math.abs(d).toFixed(2))) })
  }

  async function los(e: SubmitEvent) {
    e.preventDefault()
    busy = true
    error = null
    try {
      const r = await command('regel.zuruecknehmen', { regel_id: regel.regel_id, vorschau_hash: v.vorschau_hash, begruendung: grund.trim(), auswahl: { ...(v.teile > 1 ? { teil: v.teil } : {}), ...(fest.length ? { festgeschrieben: fest } : {}) } })
      toast(t('rn.done', { n: r.anzahl }))
      fertig()
      go(close)
    } catch (err) {
      error = err
    } finally {
      busy = false
    }
  }
</script>

<Sheet title={t('rn.do')} sub={v.satz} {close} trail={[[t('konto.titel'), '#/konto'], [t('konto.tab.automatisierung'), '#/konto/automatisierung'], [regel.name, close]]}>
  <form id="rn-form" class="stack" onsubmit={los}>
    {#if v.aktiv}<p class="note">{t('rn.aktiv')}</p>{/if}
    <section>
      <p class="hero">{t(v.anzahl === 1 ? 'rn.n.1' : 'rn.n', { n: v.anzahl })}</p>
      <p>{v.anzahl ? t('rn.summe', { betrag: geld(v.brutto) }) : t('rn.leer')}</p>
      {#if v.teile > 1}<p class="quiet">{t('rn.teil', { k: v.teil, n: v.teile })}</p>{/if}
    </section>
    {#if v.zeitraeume.length}
      <section aria-labelledby="rn-z">
        <h3 id="rn-z" class="label">{t('rn.zeitraeume')}</h3>
        <ul class="zeilen">
          {#each v.zeitraeume as z (z.meldung)}
            <li class="zr">
              <span class="strong">{z.bezeichnung}</span><span class="quiet">{t(fest.includes(z.meldung) ? 'rn.z.uebermittelt.ein' : (`rn.z.${z.zustand}` as Key))}</span><span class="quiet num voll">{t(z.anzahl === 1 ? 'rn.z.n.1' : 'rn.z.n', { n: z.anzahl })} · {zahllast(z)}</span>
              {#if z.zustand === 'uebermittelt' || fest.includes(z.meldung)}
                <label class="ein"><input type="checkbox" checked={fest.includes(z.meldung)} onchange={(e) => einbeziehen(z.meldung, e.currentTarget.checked)} /> {t('rn.z.einbeziehen')}</label>
              {#if fest.includes(z.meldung)}<span class="ein strong">{t('rn.z.folge', { zeitraum: z.bezeichnung.replace(/^Voranmeldung /, '') })}</span>{/if}
              {/if}
            </li>
          {/each}
        </ul>
        {#if v.zeitraeume.some((z) => z.zustand === 'uebermittelt') || fest.length}<p class="quiet">{t('rn.z.einbeziehen.l')}</p>{/if}
      </section>
    {/if}
    <section aria-labelledby="rn-s">
      <h3 id="rn-s" class="label">{t('rn.skip')}</h3>
      {#if v.uebersprungen.length}
        <p class="quiet">{t('rn.skip.line')}</p>
        <ul class="zeilen">
          {#each v.uebersprungen as g (g.grund)}
            <li><span><span class="strong">{t(`rn.g.${g.grund}` as Key)}</span><br /><span class="quiet">{g.naechster_schritt}</span></span><span class="num">{g.anzahl}</span><span class="num">{geld(g.brutto)}</span></li>
          {/each}
        </ul>
      {:else}
        <p class="quiet">{t('rn.skip.keine')}</p>
      {/if}
    </section>
    <section aria-labelledby="rn-l">
      <h3 id="rn-l" class="label">{t('rn.liste')}</h3>
      <p>{t('rn.liste.line')}</p>
      <p class="quiet">{t('rn.liste.n', { r: verschickt('rechnung.') + verschickt('serie.'), m: verschickt('mahnung.') })}{#if n('stammdaten')}{' · '}{t('rn.liste.stammdaten', { s: n('stammdaten') })}{/if}</p>
    </section>
    <Warnungen warnungen={v.warnungen.filter((w) => w.code !== 'uebersprungen')} />
    <div class="field">
      <label for="rn-grund">{t('rn.grund')}</label>
      <textarea id="rn-grund" rows="2" bind:value={grund} placeholder={t('rn.grund.ph')} required></textarea>
    </div>
    <p class="strong">{t('rn.final')}</p>
    <Refusal {error} />
  </form>
  {#snippet foot()}
    <a class="btn" href={close}>{t('aktion.abbrechen')}</a>
    <button class="btn primary" form="rn-form" disabled={busy || v.aktiv || !v.anzahl || !grund.trim()}>{t(v.anzahl === 1 ? 'rn.confirm.1' : 'rn.confirm', { n: v.anzahl })}</button>
  {/snippet}
</Sheet>

<style>
  section {
    display: grid;
    gap: var(--s2, 8px);
  }
  .zeilen {
    list-style: none;
    padding: 0;
    display: grid;
    gap: var(--s2, 8px);
  }
  .zeilen li {
    display: grid;
    grid-template-columns: minmax(0, 1fr) auto auto;
    gap: var(--s3, 12px);
    align-items: baseline;
  }
  .ein {
    grid-column: 1 / -1;
  }
  /* A period: name and state on one line, the count and the Zahllast below, the choice under it. */
  .zeilen li.zr {
    display: flex;
    flex-wrap: wrap;
    column-gap: var(--s3, 12px);
    row-gap: var(--s1, 4px);
  }
  .zr .voll,
  .zr .ein {
    flex: 1 1 100%;
  }
  .field textarea {
    width: 100%;
    box-sizing: border-box;
  }
  @media (max-width: 760px) {
    .zeilen li {
      grid-template-columns: minmax(0, 1fr) auto;
    }
    .zeilen li > :first-child {
      grid-column: 1 / -1;
    }
  }
</style>
