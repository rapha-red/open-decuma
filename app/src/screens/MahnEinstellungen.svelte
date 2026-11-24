<script lang="ts">
  // Settings of the Mahnwesen (`#/einnahmen/mahnungen/einstellungen`): 1 to 4 levels with days
  // after the due date, subject, text with placeholders and an optional fee; Verzugszinsen; the
  // sender; "Vor dem Senden bestätigen"; automatic drafts. Fee and interest have no built-in value:
  // the empty fee shows an example. What may be charged is stated as the instance states it.
  import { command, query } from '../lib/api'
  import { t } from '../lib/i18n.svelte'
  import { go } from '../lib/router.svelte'
  import { toast } from '../lib/toast.svelte'
  import { cent, dezimal, eingabe } from '../lib/buch'
  import type { Mahnwesen } from '../lib/einnahmen.svelte'
  import type { Key } from '../lib/strings'
  import Sheet from '../lib/Sheet.svelte'
  import Refusal from '../lib/Refusal.svelte'

  let { close, trail }: { close: string; trail: [string, string][] } = $props()
  type Stufe = { tage: number; betreff: string; text: string; gebuehr: string }
  let mw = $state<Mahnwesen | null>(null)
  let stufen = $state<Stufe[]>([])
  const f = $state({ verzugszinsen: false, absender_email: '', vor_dem_senden_bestaetigen: true, automatisch_erstellen: false, zinsbeginn_am_zugangstag: false, jahr_365: false, pauschale_als_kosten: true, pauschale_fordern: false, hinweis_30_tage: false })
  // The conventions the law leaves open, each a plain switch.
  const OFFEN = ['pauschale_fordern', 'pauschale_als_kosten', 'zinsbeginn_am_zugangstag', 'jahr_365', 'hinweis_30_tage'] as const
  let error = $state<unknown>(null)
  let busy = $state(false)
  query('mahnwesen.einstellungen', {}).then(
    (m) => {
      mw = m
      stufen = m.stufen.map((s) => ({ tage: s.tage, betreff: s.betreff, text: s.text, gebuehr: s.gebuehr == null ? '' : eingabe(cent(String(s.gebuehr))) }))
      Object.assign(f, { verzugszinsen: m.verzugszinsen, absender_email: m.absender_email ?? '', vor_dem_senden_bestaetigen: m.vor_dem_senden_bestaetigen, automatisch_erstellen: m.automatisch_erstellen })
      for (const k of OFFEN) if (typeof m[k] === 'boolean') f[k] = m[k]!
    },
    (e) => (error = e),
  )
  function anzahl(n: number) {
    while (stufen.length > n) stufen.pop()
    while (stufen.length < n) {
      const l = stufen.at(-1)
      stufen.push({ tage: (l?.tage ?? 0) + 14, betreff: l?.betreff ?? '', text: l?.text ?? mw?.beispiele.text ?? '', gebuehr: '' })
    }
  }
  async function speichern(e: SubmitEvent) {
    e.preventDefault()
    busy = true
    error = null
    try {
      const r = await command('mahnwesen.einstellen', {
        stufen: stufen.map((s) => {
          const c = cent(s.gebuehr)
          return { tage: Number(s.tage), betreff: s.betreff, text: s.text, gebuehr: s.gebuehr.trim() ? (c === null ? s.gebuehr : dezimal(c)) : undefined }
        }),
        verzugszinsen: f.verzugszinsen,
        absender_email: f.absender_email.trim() || undefined,
        vor_dem_senden_bestaetigen: f.vor_dem_senden_bestaetigen,
        automatisch_erstellen: f.automatisch_erstellen,
        ...Object.fromEntries(OFFEN.map((k) => [k, f[k]])),
      } as never)
      // Warnings (a fee before Verzug) come with the confirmation, as they arrived.
      toast([t('ma.gespeichert'), ...((r as { warnungen?: { text: string }[] }).warnungen ?? []).map((w) => w.text)].join(' '))
      go(close)
    } catch (err) {
      error = err
    } finally {
      busy = false
    }
  }
</script>

<Sheet title={t('ma.einstellungen')} sub={t('ma.einstellungen.zeile')} {close} {trail}>
  {#if mw}
    <form id="mw-form" onsubmit={speichern}>
      <div class="field">
        <span class="label" id="mw-n">{t('ma.anzahl')}</span>
        <div class="seg" role="group" aria-labelledby="mw-n">
          {#each [1, 2, 3, 4] as n (n)}<button type="button" class="btn" aria-pressed={stufen.length === n} onclick={() => anzahl(n)}>{n}</button>{/each}
        </div>
      </div>
      {#each stufen as s, i (i)}
        <fieldset class="stufe">
          <legend>{t('ma.stufe.n', { n: i + 1 })}</legend>
          <div class="paar">
            <label class="field"><span>{t('ma.tage_nach')}</span><input type="number" min="1" bind:value={s.tage} required /></label>
            <label class="field"><span>{t('ma.gebuehr')}</span><input inputmode="decimal" bind:value={s.gebuehr} placeholder={eingabe(cent(mw.beispiele.gebuehr))} /></label>
          </div>
          <label class="field"><span>{t('ma.betreff')}</span><input bind:value={s.betreff} required /></label>
          <label class="field"><span>{t('ma.text')}</span><textarea class="md" rows="5" bind:value={s.text} required></textarea></label>
        </fieldset>
      {/each}
      <p class="quiet small">{t('ma.platzhalter')}: {#each mw.platzhalter as p (p)}<code class="mono">{'{' + p + '}'}</code> {/each}</p>
      <label class="check"><input type="checkbox" bind:checked={f.verzugszinsen} /><span>{t('ma.verzugszinsen')}</span></label>
      {#if mw.basiszins}<p class="quiet small">{t('ma.basiszins', { satz: String(mw.basiszins.satz) })}</p>{/if}
      {#if mw.hinweise.length}
        <ul class="hinweise quiet small">{#each mw.hinweise as h (h.text)}<li>{h.text} <a href={h.quelle_url} target="_blank" rel="noreferrer">{h.norm}</a></li>{/each}</ul>
      {/if}
      <fieldset class="stufe">
        <legend>{t('ma.regeln')}</legend>
        {#each OFFEN as k (k)}<label class="check"><input type="checkbox" bind:checked={f[k]} /><span>{t(`ma.${k}` as Key)}</span></label>{/each}
      </fieldset>
      <label class="field unter"><span>{t('ma.absender')}</span><input type="email" bind:value={f.absender_email} autocomplete="off" /></label>
      <label class="check"><input type="checkbox" role="switch" bind:checked={f.vor_dem_senden_bestaetigen} /><span>{t('ma.bestaetigen')}</span></label>
      <label class="check"><input type="checkbox" role="switch" bind:checked={f.automatisch_erstellen} /><span>{t('ma.automatisch')}</span></label>
      <p class="quiet small">{t('ma.agent')}</p>
    </form>
  {/if}
  <Refusal {error} />
  {#snippet foot()}
    <a class="btn" href={close}>{t('aktion.abbrechen')}</a>
    <button type="submit" form="mw-form" class="btn primary" disabled={busy || !mw}>{t('aktion.speichern')}</button>
  {/snippet}
</Sheet>

<style>
  .seg {
    display: flex;
    gap: var(--s2);
  }
  .seg [aria-pressed='true'] {
    background: var(--ink);
    color: var(--bg);
    border-color: var(--ink);
  }
  .stufe {
    border: 0;
    border-top: var(--hairline);
    padding: var(--s3) 0 0;
    margin: 0 0 var(--s3);
    min-width: 0;
  }
  .stufe legend {
    font-weight: var(--fw-semibold);
    padding: 0 var(--s2) 0 0;
  }
  .hinweise {
    padding-left: var(--s4);
  }
</style>
