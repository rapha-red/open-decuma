<script lang="ts">
  // The Lohnsteuer-Anmeldung of an Anmeldungszeitraum as a Meldung: its Kennzahlen in the order of
  // the form, each opening the Abrechnungen it sums; the Rückfrage on Kennzahl 86 when the staff
  // changed in the period (the three possible counts, a person confirms one, the Freigabe waits);
  // the next step and the way to the shared Freigabe screen.
  import { command, query } from '../../lib/api'
  import { t, datum } from '../../lib/i18n.svelte'
  import type { Key } from '../../lib/strings'
  import { geld } from '../../lib/buch'
  import { toast } from '../../lib/toast.svelte'
  import { zeitraumName, monatName, type Anmeldung, type Arbeitnehmer } from '../../lib/lohn'
  import Naechster from '../../lib/Naechster.svelte'
  import Refusal from '../../lib/Refusal.svelte'
  import Crumbs from '../../lib/Crumbs.svelte'

  let { zeitraum }: { zeitraum: string } = $props()
  let a = $state<Anmeldung | null>(null)
  let personen = $state<Arbeitnehmer[]>([])
  let error = $state<unknown>(null)
  let fehler = $state<unknown>(null)
  async function laden() {
    try {
      const [x, p] = await Promise.all([query('lohnsteuer_anmeldung.lesen', { zeitraum }), query('arbeitnehmer.liste', {})])
      a = x
      personen = p.arbeitnehmer
    } catch (e) {
      error = e
    }
  }
  laden()
  const titel = $derived(t('lohn.lsta.titel', { zeitraum: zeitraumName(zeitraum) }))
  const freigabe = $derived(`#/steuern/lsta-${zeitraum}/freigabe`)
  const name = (nr: number) => personen.find((p) => p.personalnummer === nr)?.name ?? String(nr)
  const rf = $derived(a?.rueckfrage_zahl_arbeitnehmer ?? null)
  const offen86 = $derived(!!rf && rf.bestaetigt == null)
  let auf = $state<string | null>(null)
  let andere = $state<number | null>(null)
  const zahl = (kz: string, w: string | number) => (kz === '86' ? (offen86 ? '–' : String(w)) : geld(w))
  const zaehlungen = $derived(rf ? ([['ende', rf.am_ende], ['alle', rf.beschaeftigt], ['lohn', rf.mit_lohn]] as const) : [])
  async function bestaetigen(n: number) {
    fehler = null
    try {
      await command('lohnsteuer_anmeldung.zahl_arbeitnehmer_bestaetigen', { zeitraum, anzahl: n })
      toast(t('lohn.k86.ok', { n }))
      await laden()
    } catch (e) {
      fehler = e
    }
  }
  const zustand = $derived(a?.zustand ?? '')
  const cta = $derived(zustand === 'uebermittelt' ? 'meldung.cta.protokoll' : zustand === 'freigegeben' ? 'meldung.cta.ticket' : zustand === 'berichtigung_noetig' ? 'meldung.cta.again' : 'meldung.cta')
</script>

<Crumbs trail={[[t('lohn.m.lsta'), '#/lohn/meldungen']]} current={titel} />
<Refusal {error} />
{#if a}
  <header class="kopf">
    <span class="status {zustand === 'uebermittelt' ? 'an' : offen86 || zustand === 'berichtigung_noetig' ? 'attn' : ''}" data-testid="zustand">{t(offen86 && zustand === 'entwurf' ? 'lohn.zustand.rueckfrage' : (`lohn.zustand.${zustand}` as Key))}</span>
    <h2>{titel}</h2>
    <p class="small quiet">
      {#if a.stand && (a.stand as { steuernummer?: string }).steuernummer}{t('lb.stnr')} <span class="mono">{(a.stand as { steuernummer?: string }).steuernummer}</span> · {/if}
      {#if a.frist}{t('lohn.lsta.frist', { datum: datum(a.frist) })}{/if}
      {#if a.zahlung_bis}{' · '}{t('lohn.lsta.zahlung', { datum: datum(a.zahlung_bis) })}{/if}
    </p>
  </header>

  <Naechster text={a.naechster_schritt.text} attn={!!a.freigabe_fehlt} />

  {#if rf && zustand !== 'uebermittelt'}
    <section class="note" class:attn={offen86} data-testid="kz86">
      <p><strong>{t('lohn.k86.frage')}</strong></p>
      <ul class="zaehlungen">
        {#each zaehlungen as [k, n] (k)}<li>{t(`lohn.k86.z.${k}`)}: <strong>{n}</strong></li>{/each}
      </ul>
      <!-- one button per distinct count, and any other count by hand -->
      <div class="wahl">
        {#each [...new Set(zaehlungen.map(([, n]) => n))] as n (n)}
          <button type="button" class="btn" aria-pressed={rf.bestaetigt === n} onclick={() => bestaetigen(n)}>{t('lohn.k86.nimm', { n })}</button>
        {/each}
        <form class="andere" onsubmit={(e) => (e.preventDefault(), andere !== null && bestaetigen(andere))}>
          <label for="k86-andere">{t('lohn.k86.andere')}</label>
          <input id="k86-andere" type="number" inputmode="numeric" min="0" step="1" bind:value={andere} required />
          <button class="btn">{t('lohn.k86.andere.ok')}</button>
        </form>
      </div>
      {#if rf.bestaetigt !== null && rf.bestaetigt !== undefined}<p class="small">{t('lohn.k86.bestaetigt', { n: rf.bestaetigt })}</p>{/if}
      <p class="small quiet">{t('lohn.k86.zeile')}</p>
      <Refusal error={fehler} />
    </section>
  {/if}

  {#each a.uebermittelt as u (u.version)}<p class="note">{t('lohn.lsta.gesendet', { n: u.version, datum: datum(u.uebermittelt_am), ticket: u.transferticket ?? '' })}</p>{/each}
  {#each a.abweichungen as w (w.kennzahl)}<p class="note attn">{t('lohn.lsta.abweichung', { kz: w.kennzahl, alt: w.uebermittelt ?? '', neu: w.berechnet ?? '' })}</p>{/each}

  <div class="table">
    <table aria-label={titel}>
      <thead><tr><th scope="col">{t('lohn.lsta.kennzahl')}</th><th scope="col" class="num">{t('lohn.lsta.wert')}</th></tr></thead>
      <tbody>
        {#each a.kennzahlen as k (k.kz)}
          <tr class:ergebnis={k.kz === '83'}>
            <td class="first">
              <span>{#if k.zeile}<span class="mono quiet">{t('anl.zeile', { n: k.zeile ?? '' }) + ' '}</span>{/if}{k.bezeichnung + ' '}<span class="mono quiet">Kz {k.kz}</span></span>
              {#if k.abrechnungen.length}<button type="button" class="link-btn" aria-expanded={auf === k.kz} onclick={() => (auf = auf === k.kz ? null : k.kz)}>{t('lohn.lsta.abrechnungen', { n: k.abrechnungen.length })}</button>{/if}
            </td>
            <td class="num amount" data-testid={'kz-' + k.kz}>{zahl(k.kz, k.wert)}</td>
          </tr>
          {#if auf === k.kz}
            {#each k.abrechnungen as h, i (i)}
              <tr class="unter"><td class="first quiet"><a href={`#/lohn/abrechnungen?monat=${h.monat}`}>{monatName(h.monat)}</a> · {name(h.personalnummer)}</td><td class="num">{k.kz === '86' ? '1' : geld(h.betrag)}</td></tr>
            {/each}
          {/if}
        {/each}
      </tbody>
    </table>
  </div>
  {#if a.nicht_unterstuetzt.length}
    <details class="mehr">
      <summary>{t('lohn.lsta.leer', { n: a.nicht_unterstuetzt.length })}</summary>
      <ul class="plain small">{#each a.nicht_unterstuetzt as n (n.kennzahl)}<li><span class="mono quiet">Kz {n.kennzahl}</span> {n.grund}</li>{/each}</ul>
    </details>
  {/if}

  <div class="actions left cta">
    {#if a.freigabe_fehlt && zustand !== 'uebermittelt' && zustand !== 'freigegeben'}
      <button type="button" class="btn primary" disabled>{t(cta as Key)}</button>
      <span class="small quiet" data-testid="fehlt">{a.freigabe_fehlt.text}</span>
    {:else}
      <a class="btn primary" href={freigabe}>{t(cta as Key)}</a>
    {/if}
  </div>
{/if}

<style>
  .kopf {
    margin: var(--s3) 0 var(--s4);
  }
  .kopf h2 {
    margin: var(--s1) 0;
  }
  .zaehlungen {
    list-style: none;
    padding: 0;
    margin: var(--s2) 0;
    display: grid;
    gap: var(--s2);
  }
  .wahl,
  .andere {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--s2) var(--s3);
  }
  .andere input {
    width: 6em;
  }
  td.first {
    display: flex;
    flex-wrap: wrap;
    align-items: baseline;
    gap: var(--s1) var(--s3);
  }
  .unter td {
    background: var(--chrome);
    font-size: var(--fs-sm);
  }
  .ergebnis td {
    font-weight: var(--fw-semibold);
  }
  .cta {
    margin-top: var(--s5);
    align-items: center;
  }
  .mehr {
    margin-top: var(--s4);
  }
  .plain {
    list-style: none;
    padding: 0;
  }
</style>
