<script lang="ts">
  // Jahresende of payroll: the Lohnsteuerbescheinigung per person (lohnsteuerbescheinigung.lesen) as
  // values by the numbers of the official Muster with "Kopieren", and the yearly reports for the
  // SV-Meldeportal (sv_meldung.liste, Jahresmeldung). Decuma prepares; the person enters and sends.
  import { query, type Schemas } from '../../lib/api'
  import { t, datum } from '../../lib/i18n.svelte'
  import { geld } from '../../lib/buch'
  import { href, route } from '../../lib/router.svelte'
  import { toast } from '../../lib/toast.svelte'
  import { heute } from '../../lib/mandant'
  import type { Arbeitnehmer } from '../../lib/lohn'
  import Sheet from '../../lib/Sheet.svelte'
  import Refusal from '../../lib/Refusal.svelte'
  import Icon from '../../lib/Icon.svelte'
  import SvBlatt from './SvBlatt.svelte'
  import Kalender from './Kalender.svelte'
  import { JAHRESMELDUNGEN } from '../../lib/lohn'

  let { id }: { id?: string } = $props()
  const jahr = $derived(/^\d{4}$/.test(route.query.jahr ?? '') ? +route.query.jahr : +heute().slice(0, 4))
  const ZU = $derived(href('/lohn/jahr', { jahr: route.query.jahr }))
  let personen = $state<Arbeitnehmer[]>([])
  let sv = $state<Schemas['SvMeldung'][]>([])
  let error = $state<unknown>(null)
  async function laden() {
    try {
      const [a, s] = await Promise.all([query('arbeitnehmer.liste', {}), query('sv_meldung.liste', { jahr })])
      personen = a.arbeitnehmer
      sv = s.meldungen.filter((m) => JAHRESMELDUNGEN.includes(m.art))
    } catch (e) {
      error = e
    }
  }
  laden()

  let lsb = $state<Schemas['Lohnsteuerbescheinigung'] | null>(null)
  let lsbFehler = $state<unknown>(null)
  $effect(() => {
    const a = id?.startsWith('lsb-') ? id.slice(4) : null
    lsb = null
    lsbFehler = null
    if (a)
      query('lohnsteuerbescheinigung.lesen', { arbeitnehmer_id: a, jahr }).then(
        (r) => (lsb = r),
        (e) => (lsbFehler = e),
      )
  })
  const blatt = $derived(id?.startsWith('sv-') ? sv.find((m) => m.schluessel === id.slice(3)) : undefined)
  async function kopieren(w: string) {
    try {
      await navigator.clipboard.writeText(w)
      toast(t('toast.kopiert'))
    } catch {
      /* no clipboard */
    }
  }
  const de = (x: string | number) => Number(x).toFixed(2).replace('.', ',')
</script>

<nav class="monate" aria-label={t('lohn.j.jahr')}>
  <a class="icon-btn" href={href('/lohn/jahr', { jahr: String(jahr - 1) })} aria-label={t('lohn.j.vorher')}><Icon name="links" /></a>
  <h2 data-testid="jahr">{jahr}</h2>
  <a class="icon-btn" href={href('/lohn/jahr', { jahr: String(jahr + 1) })} aria-label={t('lohn.j.nachher')}><Icon name="right" /></a>
</nav>
<Refusal {error} />

<section>
  <h2 class="list-head">{t('lohn.j.lsb', { jahr })}</h2>
  <p class="small quiet">{t('lohn.j.lsb.zeile')}</p>
  <ul class="rows">
    {#each personen as p (p.arbeitnehmer_id)}
      <li><a href={href(`/lohn/jahr/lsb-${p.arbeitnehmer_id}`, { jahr: route.query.jahr })}>{p.name}</a> <span class="status">{t('lohn.wer.decuma')}</span></li>
    {/each}
  </ul>
</section>

<section class="block">
  <h2 class="list-head">{t('lohn.j.sv')}</h2>
  {#if sv.length}
    <ul class="rows">
      {#each sv as m (m.schluessel)}
        <li>
          <a href={href(`/lohn/jahr/sv-${m.schluessel}`, { jahr: route.query.jahr })}>{m.titel}</a>
          <span class="status {m.vermerk ? 'an' : 'attn'}">{m.vermerk ? t('lohn.sv.am', { datum: datum(m.vermerk.am) }) : m.frist ? t('lohn.sv.frist', { datum: datum(m.frist) }) : ''}</span>
        </li>
      {/each}
    </ul>
  {:else}
    <p class="small quiet">{t('lohn.j.sv.leer')}</p>
  {/if}
</section>

{#key jahr}<Kalender {jahr} />{/key}

{#if blatt}
  <SvBlatt m={blatt} {jahr} close={ZU.slice(1)} trail={[[t('nav.lohn'), ZU]]} geaendert={laden} />
{:else if id?.startsWith('lsb-')}
  <Sheet title={lsb ? t('lohn.j.lsb.titel', { name: lsb.name, jahr }) : t('lohn.j.lsb', { jahr })} sub={lsb ? t('lohn.sv.frist', { datum: datum(lsb.frist) }) : undefined} close={ZU.slice(1)} trail={[[t('nav.lohn'), ZU]]}>
    <Refusal error={lsbFehler} />
    {#if lsb}
      <dl class="kv">
        <div><dt>{t('lohn.j.zeitraum')}</dt><dd>{datum(lsb.von)} – {datum(lsb.bis)}</dd></div>
        <div><dt>{t('lohn.p.klasse')}</dt><dd>{lsb.merkmale.steuerklasse} · {t('lohn.p.zkf')} {lsb.merkmale.kinderfreibetraege}</dd></div>
        {#if Number(lsb.merkmale.private_basisbeitraege_monat) > 0}<div><dt>{t('lohn.j.pkv')}</dt><dd>{geld(lsb.merkmale.private_basisbeitraege_monat)}</dd></div>{/if}
        {#if lsb.finanzamt}<div><dt>{t('lb.finanzamt')}</dt><dd>{lsb.finanzamt}</dd></div>{/if}
        {#if lsb.steuernummer}<div><dt>{t('lb.stnr')}</dt><dd class="mono">{lsb.steuernummer}</dd></div>{/if}
      </dl>
      <ol class="blatt" data-testid="lsb">
        {#each lsb.zeilen as z (z.nr)}
          <li>
            <span class="mono quiet">{z.nr}</span>
            <span>{z.bezeichnung}{#each z.bestandteile as [n, b] (n)}<br /><span class="small quiet">{n}: {geld(b)}</span>{/each}</span>
            {#if z.betrag !== null && z.betrag !== undefined}
              <span class="num">{geld(z.betrag)}</span>
              <button type="button" class="btn kopieren" onclick={() => kopieren(de(z.betrag!))} aria-label={t('hand.kopieren.wert', { wert: z.nr })}>{t('hand.kopieren')}</button>
            {:else}
              <span class="small quiet">{t('lohn.sv.selbst.lsb')}</span><span></span>
            {/if}
          </li>
        {/each}
      </ol>
      {#if lsb.rueckfrage}<p class="note">{lsb.rueckfrage}</p>{/if}
      <p class="small quiet">{t('lohn.j.lsb.hand')}</p>
    {/if}
  </Sheet>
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
    min-width: 10ch;
    text-align: center;
  }
  .block {
    margin-top: var(--s6);
  }
  .rows {
    list-style: none;
    padding: 0;
  }
  .rows li {
    display: flex;
    flex-wrap: wrap;
    justify-content: space-between;
    gap: var(--s2);
    padding: var(--s2) 0;
    border-bottom: var(--hairline);
  }
  .blatt {
    list-style: none;
    margin: var(--s3) 0;
    padding: 0;
  }
  .blatt li {
    display: grid;
    grid-template-columns: 40px minmax(0, 1fr) auto auto;
    gap: var(--s2) var(--s3);
    align-items: center;
    min-height: 44px;
    border-bottom: var(--hairline);
  }
  @media (max-width: 760px) {
    .blatt li {
      grid-template-columns: 34px minmax(0, 1fr) auto;
    }
    .blatt li > :nth-child(3) {
      grid-column: 2;
    }
  }
</style>
