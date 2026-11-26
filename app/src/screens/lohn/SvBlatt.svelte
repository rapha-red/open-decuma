<script lang="ts">
  // One prepared report for the SV-Meldeportal: the portal form, its Frist, the values with
  // "Kopieren" in the order of the statutory content; a value the product does not hold reads
  // "trägst du im Portal ein". The person types and sends it there, then records it here. Nothing is
  // transferred into the portal.
  import { command, type Schemas } from '../../lib/api'
  import { t, datum } from '../../lib/i18n.svelte'
  import { toast } from '../../lib/toast.svelte'
  import { heute } from '../../lib/mandant'
  import Sheet from '../../lib/Sheet.svelte'
  import Refusal from '../../lib/Refusal.svelte'
  import Warnungen from '../../lib/Warnungen.svelte'

  let { m, jahr, close, trail, geaendert }: { m: Schemas['SvMeldung']; jahr: number; close: string; trail: [string, string][]; geaendert: () => void } = $props()
  let am = $state('')
  let fehler = $state<unknown>(null)
  let warnungen = $state<{ code: string; text: string }[]>([])
  async function kopieren(w: string) {
    try {
      await navigator.clipboard.writeText(w)
      toast(t('toast.kopiert'))
    } catch {
      /* no clipboard: the value stays readable to type */
    }
  }
  async function vermerken(e: SubmitEvent) {
    e.preventDefault()
    fehler = null
    try {
      const r = await command('sv_meldung.vermerken', { jahr, schluessel: m.schluessel, am })
      warnungen = r.warnungen ?? []
      toast(t('lohn.sv.vermerkt'))
      geaendert()
    } catch (x) {
      fehler = x
    }
  }
  async function zuruecknehmen() {
    fehler = null
    try {
      await command('sv_meldung.zuruecknehmen', { vermerk_id: m.vermerk!.vermerk_id })
      geaendert()
    } catch (x) {
      fehler = x
    }
  }
</script>

<Sheet title={m.titel} sub={m.frist ? t('lohn.sv.frist', { datum: datum(m.frist) }) : undefined} {close} {trail}>
  <p>{t('lohn.sv.tippe', { formular: m.formular })} <span class="status">{t('lohn.wer.hand')}</span></p>
  <ol class="blatt" data-testid="sv-blatt">
    {#each m.felder as f (f.feld)}
      <li>
        <span class="lbl">{f.feld}{#if f.vorschlag}<br /><span class="status attn">{t('lohn.sv.vorschlag')}</span>{/if}</span>
        {#if f.wert}
          <span class="num wert">{f.wert}</span>
          <button type="button" class="btn kopieren" onclick={() => kopieren(f.wert!)} aria-label={t('hand.kopieren.wert', { wert: f.feld })}>{t('hand.kopieren')}</button>
        {:else}
          <span class="small quiet selbst">{t('lohn.sv.selbst')}</span><span></span>
        {/if}
      </li>
    {/each}
  </ol>
  {#if m.rueckfrage}<p class="note attn" data-testid="sv-rueckfrage">{m.rueckfrage}</p>{/if}
  <p class="small quiet">{t('lohn.sv.portal')}</p>
  <Warnungen {warnungen} />
  <Refusal error={fehler} />
  {#snippet foot()}
    {#if m.vermerk}
      <span class="small">{t('lohn.sv.am', { datum: datum(m.vermerk.am) })}</span>
      <button type="button" class="btn" onclick={zuruecknehmen}>{t('lohn.sv.zurueck')}</button>
    {:else}
      <form class="am" onsubmit={vermerken}>
        <label class="field"><span>{t('lohn.sv.abgegeben_am')}</span><input type="date" bind:value={am} max={heute()} required /></label>
        <button class="btn primary">{t('lohn.sv.vermerken')}</button>
      </form>
    {/if}
  {/snippet}
</Sheet>

<style>
  .blatt {
    list-style: none;
    margin: var(--s3) 0;
    padding: 0;
  }
  .blatt li {
    display: grid;
    grid-template-columns: minmax(0, 1fr) auto auto;
    gap: var(--s2) var(--s3);
    align-items: center;
    min-height: 44px;
    border-bottom: var(--hairline);
  }
  .selbst {
    text-align: right;
  }
  .am {
    display: flex;
    flex-wrap: wrap;
    gap: var(--s2);
    align-items: end;
  }
  @media (max-width: 760px) {
    .blatt li {
      grid-template-columns: minmax(0, 1fr) auto;
    }
    .blatt .lbl {
      grid-column: 1 / -1;
    }
  }
</style>
