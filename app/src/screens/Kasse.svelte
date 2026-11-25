<script lang="ts">
  // Ausgaben > Kasse (D-279): the Kassenbuch of the Kasse. Without a Kasse the empty state says
  // what it is for and what not, and adds one with its Anfangsbestand. With one: every entry with
  // consecutive number, day of the cash event, time of recording ("nachgetragen" after more than
  // one business day), kind, Beleg and balance; "Stornieren" per entry; the Kassensturz as its own
  // step. Betriebseinnahmen and -ausgaben come from the capture with "Wie bezahlt? Bar".
  import { command, query, type Schemas } from '../lib/api'
  import { app } from '../lib/app.svelte'
  import { t, datum } from '../lib/i18n.svelte'
  import { seg } from '../lib/router.svelte'
  import { toast } from '../lib/toast.svelte'
  import { tip } from '../lib/tip'
  import { cent, dezimal, eingabe, geld } from '../lib/buch'
  import { heute } from '../lib/mandant'
  import type { Key } from '../lib/strings'
  import AusgabenTabs from '../lib/AusgabenTabs.svelte'
  import Sheet from '../lib/Sheet.svelte'
  import Refusal from '../lib/Refusal.svelte'
  import Confirm from '../lib/Confirm.svelte'

  const s = $derived(seg())
  let kassen = $state<Schemas['Kasse'][] | null>(null)
  let buch = $state<Schemas['Kassenbuch'] | null>(null)
  let error = $state<unknown>(null)
  const firma = $derived(app.info?.mandantenart === 'juristische_person')
  async function laden() {
    try {
      kassen = await query('kasse.liste', {})
      buch = kassen[0] ? await query('kassenbuch.lesen', { kasse_id: kassen[0].kasse_id }) : null
    } catch (e) {
      error = e
    }
  }
  laden()

  // Kasse hinzufügen
  const neu = $state({ name: 'Kasse', anfang: eingabe(0), am: heute() })
  async function anlegen(e: SubmitEvent) {
    e.preventDefault()
    error = null
    try {
      await command('kasse.anlegen', { name: neu.name.trim(), anfangsbestand: dezimal(cent(neu.anfang) ?? 0), eroeffnet_am: neu.am })
      await laden()
    } catch (err) {
      error = err
    }
  }

  // An entry without a capture: Privateinlage, Privatentnahme (Eigenbeleg), Geldtransit.
  const ARTEN = $derived(firma ? (['geldtransit'] as const) : (['privateinlage', 'privatentnahme', 'geldtransit'] as const))
  const e = $state({ art: 'geldtransit' as 'privateinlage' | 'privatentnahme' | 'geldtransit', datum: heute(), betrag: '', text: '', zurBank: true })
  let fehler = $state<unknown>(null)
  let busy = $state(false)
  async function eintragen(ev: SubmitEvent) {
    ev.preventDefault()
    if (!buch) return
    busy = true
    fehler = null
    try {
      const betrag = dezimal(cent(e.betrag) ?? 0)
      const text = e.text.trim() || t(`kb.a.${e.art}` as Key)
      // The Eigenbeleg of a private movement or a transfer without a slip: who, what for, why no document.
      const eigenbeleg = { begruendung: t('kb.eigen.begruendung'), empfaenger: e.art === 'geldtransit' ? t('kb.eigen.bank') : app.mandant?.anzeigename ?? '', zweck: text }
      await command('kassenbuch.eintragen', { kasse_id: buch.kasse.kasse_id, art: e.art, datum: e.datum, betrag, text, zur_bank: e.art === 'geldtransit' ? e.zurBank : undefined, eigenbeleg })
      toast(t('toast.gespeichert'))
      e.betrag = ''
      e.text = ''
      await laden()
    } catch (err) {
      fehler = err
    } finally {
      busy = false
    }
  }

  let storno = $state<Schemas['Kassenbuch']['eintraege'][number] | null>(null)
  let stornoFrage = $state(false)
  async function stornieren() {
    await command('kassenbuch.stornieren', { eintrag_id: storno!.eintrag_id })
    toast(t('kb.storno.done'))
    await laden()
  }
  const storniert = (id: string) => !!buch?.eintraege.some((x) => x.storno_von === id)

  // Kassensturz: the proposal first, then the entry of the difference.
  const k = $state({ datum: heute(), gezaehlt: '' })
  let sturz = $state<Schemas['Kassensturz'] | null>(null)
  let sturzFehler = $state<unknown>(null)
  async function sturzPruefen(buchen: boolean) {
    sturzFehler = null
    try {
      sturz = await command('kassensturz.erfassen', { kasse_id: buch!.kasse.kasse_id, datum: k.datum, gezaehlt: dezimal(cent(k.gezaehlt) ?? 0), buchen })
      if (buchen) {
        toast(t('kb.ks.done'))
        await laden()
        location.hash = '#/ausgaben/kasse'
      }
    } catch (err) {
      sturzFehler = err
    }
  }
</script>

<section class="page">
  <div class="page-head"><h1>{t('nav.ausgaben')}</h1></div>
  <AusgabenTabs />
  <Refusal {error} />
  {#if kassen && !kassen.length}
    <div class="stack schmal">
      <h2>{t('kb.leer.title')}</h2>
      <p>{t('kb.leer.line')}</p>
      <p class="quiet">{t('kb.leer.nicht')}</p>
      <form class="stack" onsubmit={anlegen}>
        <label class="field"><span>{t('bank.feld.name')}</span><input bind:value={neu.name} required /></label>
        <div class="satz zwei">
          <label class="field"><span use:tip={t('kb.anfang.tip')}>{t('kb.anfang')}</span><input inputmode="decimal" bind:value={neu.anfang} required /></label>
          <label class="field"><span>{t('bank.feld.eroeffnet_am')}</span><input type="date" bind:value={neu.am} required /></label>
        </div>
        <p><button class="btn primary">{t('kb.leer.do')}</button></p>
      </form>
    </div>
  {:else if buch}
    <p class="lead">{buch.kasse.name}: <strong data-testid="kassenbestand">{geld(buch.endbestand)}</strong> · <span class="quiet">{t('kb.anfang')} {geld(buch.kasse.anfangsbestand)} · {datum(buch.kasse.eroeffnet_am)}</span></p>
    <p class="actions left"><a class="btn" href="#/ausgaben/kasse/kassensturz">{t('kb.ks')}</a><a class="btn" href="#/eingang/neu">{t('kb.mit_beleg')}</a></p>
    <div class="tabelle-rahmen">
      <table class="kassenbuch">
        <thead><tr><th scope="col" use:tip={t('kb.nr.tip')}>{t('kb.nr')}</th><th scope="col" use:tip={t('kb.datum.tip')}>{t('re.datum')}</th><th scope="col" class="erfasst" use:tip={t('kb.erfasst.tip')}>{t('kb.erfasst')}</th><th scope="col">{t('kb.eintrag')}</th><th scope="col" class="betrag">{t('kb.betrag')}</th><th scope="col" class="betrag">{t('kb.bestand')}</th><th scope="col" class="storno-spalte"><span class="sr">{t('kb.storno')}</span></th></tr></thead>
        <tbody>
          {#each buch.eintraege as x (x.eintrag_id)}
            <tr class:storniert={storniert(x.eintrag_id)} data-testid="kassenbuch-eintrag">
              <td class="mono">{x.nummer}</td>
              <td>{datum(x.datum)}{#if x.spaet}<br /><span class="attn small" use:tip={t('kb.nachgetragen.tip')}>{t('kb.nachgetragen')}</span>{/if}</td>
              <td class="erfasst">{datum(x.erfasst_am, true)}</td>
              <td>{t(`kb.a.${x.art}` as Key)} · {x.text}{#if x.beleg_id}{' · '}<a href={`#/belege/alle/${x.beleg_id}`}>{t('kb.beleg')}</a>{/if}{#if storniert(x.eintrag_id)}{' · '}<span class="quiet">{t('kb.storniert')}</span>{/if}{#if !x.storno_von && !storniert(x.eintrag_id)}<span class="storno-eng"><br /><button type="button" class="link-btn" onclick={() => ((storno = x), (stornoFrage = true))}>{t('kb.storno')}<span class="sr"> {x.nummer}</span></button></span>{/if}</td>
              <td class="betrag">{geld(x.betrag)}</td>
              <td class="betrag">{geld(x.bestand)}</td>
              <td class="storno-spalte">{#if !x.storno_von && !storniert(x.eintrag_id)}<button type="button" class="link-btn" onclick={() => ((storno = x), (stornoFrage = true))}>{t('kb.storno')}<span class="sr"> {x.nummer}</span></button>{/if}</td>
            </tr>
          {:else}
            <tr><td colspan="7" class="quiet">{t('kb.keine')}</td></tr>
          {/each}
        </tbody>
      </table>
    </div>

    <form class="stack schmal" onsubmit={eintragen} aria-labelledby="kb-neu">
      <h2 id="kb-neu">{t('kb.new')}</h2>
      <label class="field"><span>{t('kb.art')}</span><select bind:value={e.art}>{#each ARTEN as a (a)}<option value={a}>{t(`kb.a.${a}` as Key)}</option>{/each}</select></label>
      {#if firma}<p class="quiet small">{t('kb.gmbh')}</p>{/if}
      {#if e.art === 'geldtransit'}
        <label class="field"><span>{t('kb.richtung')}</span><select bind:value={e.zurBank}><option value={false}>{t('kb.transit.rein')}</option><option value={true}>{t('kb.transit.raus')}</option></select></label>
      {/if}
      <div class="satz zwei">
        <label class="field"><span use:tip={t('kb.datum.tip')}>{t('re.datum')}</span><input type="date" bind:value={e.datum} required /></label>
        <label class="field"><span>{t('kb.betrag')}</span><input inputmode="decimal" bind:value={e.betrag} required /></label>
      </div>
      <label class="field"><span>{t('kb.text')}</span><input bind:value={e.text} /></label>
      <p class="quiet small">{t('kb.foot')}</p>
      <Refusal error={fehler} />
      <p><button class="btn primary" disabled={busy}>{t('kb.eintragen')}</button></p>
    </form>
  {/if}
</section>

{#if s[2] === 'kassensturz' && buch}
  <Sheet title={t('kb.ks')} close="#/ausgaben/kasse" trail={[[t('nav.ausgaben'), '#/ausgaben/kasse']]}>
    <p>{t('kb.ks.line')}</p>
    <div class="satz zwei">
      <label class="field"><span>{t('re.datum')}</span><input type="date" bind:value={k.datum} oninput={() => (sturz = null)} /></label>
      <label class="field"><span>{t('kb.ks.gezaehlt')}</span><input inputmode="decimal" bind:value={k.gezaehlt} oninput={() => (sturz = null)} /></label>
    </div>
    {#if sturz}
      <dl class="kv">
        <div><dt>{t('kb.ks.soll')}</dt><dd class="betrag">{geld(sturz.sollbestand)}</dd></div>
        <div><dt>{t('kb.ks.gezaehlt')}</dt><dd class="betrag">{geld(sturz.gezaehlt)}</dd></div>
        <div><dt>{t('kb.ks.diff')}</dt><dd class="betrag" data-testid="differenz">{geld(sturz.differenz)}</dd></div>
      </dl>
      {@const d = Number(sturz.differenz)}
      <p>{d === 0 ? t('kb.ks.stimmt') : t(d < 0 ? 'kb.ks.vorschlag.fehl' : 'kb.ks.vorschlag.mehr', { betrag: geld(String(sturz.differenz).replace('-', '')), datum: datum(k.datum) })}</p>
    {/if}
    <Refusal error={sturzFehler} />
    {#snippet foot()}
      <a class="btn" href="#/ausgaben/kasse">{t('aktion.abbrechen')}</a>
      {#if sturz && Number(sturz.differenz) !== 0}<button type="button" class="btn primary" onclick={() => sturzPruefen(true)}>{t('kb.ks.eintragen')}</button>
      {:else}<button type="button" class="btn primary" disabled={!k.gezaehlt} onclick={() => sturzPruefen(false)}>{t('kb.ks.vergleichen')}</button>{/if}
    {/snippet}
  </Sheet>
{/if}

<Confirm bind:open={stornoFrage} title={t('kb.storno.frage', { nr: storno?.nummer ?? '' })} action={t('kb.storno')} onconfirm={stornieren}>
  <p>{t('kb.storno.folge')}</p>
</Confirm>

<style>
  .kassenbuch {
    width: 100%;
    border-collapse: collapse;
    font-size: var(--fs-sm);
  }
  .kassenbuch th,
  .kassenbuch td {
    text-align: left;
    padding: var(--s2);
    border-bottom: var(--hairline);
    vertical-align: top;
  }
  .kassenbuch .betrag {
    text-align: right;
    white-space: nowrap;
    font-variant-numeric: tabular-nums;
  }
  .storniert td {
    color: var(--ink-2);
  }
  .tabelle-rahmen {
    overflow-x: auto;
    max-width: 100%;
  }
  .storno-eng {
    display: none;
  }
  /* On the phone the time of recording gives way; "nachgetragen" stays under the day, and
     "Stornieren" moves under the entry instead of a column off the screen. */
  @media (max-width: 760px) {
    .kassenbuch .erfasst,
    .kassenbuch .storno-spalte {
      display: none;
    }
    .storno-eng {
      display: inline;
    }
  }
  .schmal {
    max-width: 40rem;
    margin-top: var(--s5);
  }
</style>
