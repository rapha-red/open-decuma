<script lang="ts">
  // Konto > Unternehmen > E-Mail: the receiving address of the Mandant for Belege, the senders it
  // accepts, the last messages with their result. A refused message never enters the Eingang.
  import { command, query, type Schemas } from '../lib/api'
  import { t, datum } from '../lib/i18n.svelte'
  import type { Key } from '../lib/strings'
  import { toast } from '../lib/toast.svelte'
  import Sheet from '../lib/Sheet.svelte'
  import Confirm from '../lib/Confirm.svelte'
  import Refusal from '../lib/Refusal.svelte'

  let { geaendert }: { geaendert?: () => void } = $props()
  const basis = '#/konto/unternehmen'
  let e = $state<Schemas['EmailEinstellungen'] | null>(null)
  let error = $state<unknown>(null)
  let liste = $state(false)
  let absender = $state<string[]>([])
  let neu = $state('')
  const laden = () =>
    query('email_empfang.lesen', {}).then(
      (x) => ((e = x), (absender = [...x.absender]), (liste = x.absender.length > 0)),
      (x) => (error = x),
    )
  laden()

  async function tun(fn: () => Promise<unknown>) {
    error = null
    try {
      await fn()
      toast(t('toast.gespeichert'))
    } catch (x) {
      error = x
    }
    await laden()
    geaendert?.()
  }
  const setzen = (a: string[]) => tun(() => command('email_empfang.absender_setzen', { absender: a }))
  const kopieren = async () => {
    await navigator.clipboard.writeText(e?.adresse ?? '').catch(() => {})
    toast(t('toast.kopiert'))
  }
  let frage = $state(false)
</script>

<Sheet title={t('email.titel')} sub={t('email.tip')} close={basis} trail={[[t('konto.titel'), '#/konto'], [t('konto.tab.unternehmen'), basis]]} wide>
  <Refusal {error} />
  {#if e}
    <h3>{t('email.adresse')}</h3>
    {#if e.adresse}
      <div class="secret"><code data-testid="email-adresse">{e.adresse}</code><button type="button" class="btn" onclick={kopieren}>{t('aktion.kopieren')}</button></div>
      <p><button type="button" class="link-btn" onclick={() => (frage = true)}>{t('email.neue_adresse')}</button></p>
    {:else}
      <p class="quiet">{t('email.ohne_adresse')}</p>
      <p><button type="button" class="btn primary" onclick={() => tun(() => command('email_empfang.adresse_anlegen', {}))}>{t('email.anlegen')}</button></p>
    {/if}
    {#if e.betreiber_hinweis}<p class="note">{e.betreiber_hinweis}</p>{/if}

    <fieldset>
      <legend>{t('email.wer')}</legend>
      <label class="check"><input type="radio" name="em-wer" checked={!liste} onchange={() => ((liste = false), setzen([]))} /><span>{t('email.wer.alle')}</span></label>
      <label class="check"><input type="radio" name="em-wer" checked={liste} onchange={() => (liste = true)} /><span>{t('email.wer.liste')}</span></label>
    </fieldset>
    {#if liste}
      <ul class="rows">
        {#each absender as a (a)}
          <li class="row static"><span class="row-label mono">{a}</span><span></span><button type="button" class="link-btn" onclick={() => setzen(absender.filter((x) => x !== a))}>{t('email.entfernen')}<span class="sr"> {a}</span></button></li>
        {/each}
      </ul>
      <form class="actions left" onsubmit={(x) => (x.preventDefault(), neu.trim() && setzen([...absender, neu.trim()]).then(() => (neu = '')))}>
        <label class="sr" for="em-neu">{t('email.absender.label')}</label>
        <input id="em-neu" inputmode="email" placeholder={t('email.absender.platzhalter')} bind:value={neu} autocomplete="off" />
        <button class="btn">{t('email.hinzufuegen')}</button>
      </form>
    {/if}

    <h3>{t('email.letzte')}</h3>
    {#if e.nachrichten.length}
      <ul class="rows">
        {#each e.nachrichten as n (n.nachricht_id)}
          <li class="row static" data-ergebnis={n.ergebnis}>
            <span class="row-label"><span class="mono small">{n.von}</span><br /><span class="quiet small">{datum(n.empfangen_am, true)}</span></span>
            <span class="row-value">{n.betreff ?? ''}<br /><span class="status" class:an={n.ergebnis === 'angenommen'} class:attn={n.ergebnis !== 'angenommen'}>{n.ergebnis === 'angenommen' ? t(n.rueckfrage_id ? 'email.ok.link' : 'email.ok', { n: n.beleg_ids.length }) : t(`email.grund.${n.grund}` as Key)}</span></span>
            {#if n.einlieferung_id && n.ergebnis === 'angenommen'}<a class="btn" href="#/eingang">{t('nav.eingang')}</a>{:else}<span></span>{/if}
          </li>
        {/each}
      </ul>
    {:else}
      <p class="quiet">{t('email.leer')}</p>
    {/if}
  {/if}
  {#snippet foot()}<a class="btn primary" href={basis}>{t('aktion.fertig')}</a>{/snippet}
</Sheet>

<Confirm bind:open={frage} title={t('email.neue_adresse.frage')} action={t('email.neue_adresse')} onconfirm={() => tun(() => command('email_empfang.adresse_anlegen', {}))}>
  <p>{t('email.neue_adresse.folge')}</p>
</Confirm>
