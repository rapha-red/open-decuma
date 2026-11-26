<script lang="ts">
  // Schnittstellen > Webhooks: outbound subscriptions (signed deliveries, retried, recorded) with
  // their deliveries, and the one inbound address of the Mandant. A secret is shown once.
  import { command, query, type Schemas } from '../lib/api'
  import { t, datum } from '../lib/i18n.svelte'
  import { seg } from '../lib/router.svelte'
  import type { Key } from '../lib/strings'
  import { toast } from '../lib/toast.svelte'
  import Sheet from '../lib/Sheet.svelte'
  import Table, { type Col } from '../lib/Table.svelte'
  import Confirm from '../lib/Confirm.svelte'
  import Refusal from '../lib/Refusal.svelte'

  type W = Schemas['Webhook']
  const basis = '#/konto/automatisierung/schnittstellen/webhooks'
  const s = $derived(seg())
  let hooks = $state<W[] | null>(null)
  let eingang = $state<Schemas['EingangInfo'] | null>(null)
  let typen = $state<Schemas['TypInfo'][]>([])
  let error = $state<unknown>(null)
  let reload = $state(0)
  /** A secret just created: shown once, here and nowhere else. */
  let geheim = $state<{ was: string; wert: string } | null>(null)
  const laden = () => {
    query('webhook.list', {}).then((x) => (hooks = x), (e) => (error = e))
    query('inbox_webhook.get', {}).then((x) => (eingang = x ?? null), () => {})
    reload++
  }
  laden()
  query('event.types', {}).then((x) => (typen = x), () => {})
  /** An event type in words ("Wenn eine Buchung gebucht wurde"), its code only where none is known. */
  const typText = (typ: string) => {
    const b = typen.find((x) => x.type === typ)?.description
    return b ? t('ereignis.wenn', { was: b }) : typ
  }

  async function tun(fn: () => Promise<unknown>) {
    error = null
    try {
      await fn()
    } catch (e) {
      error = e
    }
    laden()
  }
  const zustand = (w: W) => (w.active ? t('webhook.aktiv') : w.paused_reason === 'fehler' ? t('webhook.pausiert.fehler', { n: w.fehlschlaege_in_folge }) : t('webhook.paused'))
  const kopieren = async (x: string) => {
    await navigator.clipboard.writeText(x).catch(() => {})
    toast(t('toast.kopiert'))
  }

  let loeschen = $state<W | null>(null)
  let frage = $state(false)

  // new subscription
  let url = $state('')
  let ereignisse = $state<string[]>([])
  let beschreibung = $state('')
  let fehler = $state<unknown>(null)
  let neu = $state<string | null>(null)
  $effect(() => {
    if (s[4] !== 'neu') {
      url = ''
      ereignisse = []
      beschreibung = ''
      fehler = null
      neu = null
    }
  })
  async function anlegen(e: SubmitEvent) {
    e.preventDefault()
    fehler = null
    try {
      const r = await command('webhook.create', { url: url.trim(), events: ereignisse, description: beschreibung.trim() || null })
      neu = r.secret
      laden()
    } catch (err) {
      fehler = err
    }
  }

  const STATUS = ['offen', 'zugestellt', 'fehlgeschlagen']
  const cols: Col<Schemas['WebhookZustellung']>[] = [
    { key: 'ereignis_typ', label: t('ereignis.typ'), value: (z) => typText(z.event_type) },
    { key: 'erstellt_am', label: t('ereignis.zeit'), sort: true, date: true, value: (z) => datum(z.created_at, true) },
    { key: 'status', label: t('ereignis.status'), options: STATUS.map((x) => [x, t(`zustellung.${x}` as Key)]), value: (z) => t(`zustellung.${z.status}` as Key) },
    { key: 'http_code', label: t('zustellung.ergebnis'), value: (z) => [z.http_code ? `HTTP ${z.http_code}` : '', z.duration_ms != null ? `${z.duration_ms} ms` : '', t(z.attempts === 1 ? 'zustellung.versuch' : 'zustellung.versuche', { n: z.attempts }), z.error ?? ''].filter(Boolean).join(' · ') },
  ]
</script>

<p class="lead">{t('webhook.lead')}</p>
<Refusal {error} />
{#if geheim}
  <div class="note" role="status">
    <p>{t('webhook.geheim', { was: geheim.was })}</p>
    <div class="secret"><code data-testid="geheimnis">{geheim.wert}</code><button type="button" class="btn" onclick={() => kopieren(geheim!.wert)}>{t('aktion.kopieren')}</button><button type="button" class="btn" onclick={() => (geheim = null)}>{t('aktion.fertig')}</button></div>
  </div>
{/if}

<h3 class="list-head">{t('webhook.ausgehend')}</h3>
{#if hooks && !hooks.length}<p class="quiet">{t('webhook.leer')}</p>{/if}
<ul class="rows">
  {#each hooks ?? [] as w (w.webhook_id)}
    <li class="row static">
      <span class="row-label"><span class="mono">{w.url}</span>{#if w.description}<br /><span class="quiet small">{w.description}</span>{/if}</span>
      <span class="row-value"><span class="status" class:an={w.active} class:attn={w.paused_reason === 'fehler'}>{zustand(w)}</span><br /><span class="quiet small">{w.events.map(typText).join('; ')}</span></span>
      <span class="actions left">
        {#if w.active}<button type="button" class="link-btn" onclick={() => tun(() => command('webhook.pause', { webhook_id: w.webhook_id }))}>{t('webhook.pause')}<span class="sr"> {w.url}</span></button>
        {:else}<button type="button" class="link-btn" onclick={() => tun(() => command('webhook.activate', { webhook_id: w.webhook_id }))}>{t('webhook.activate')}<span class="sr"> {w.url}</span></button>{/if}
        <button type="button" class="link-btn" onclick={() => tun(async () => (geheim = { was: w.url, wert: (await command('webhook.rotate_secret', { webhook_id: w.webhook_id })).secret }))}>{t('webhook.rotieren')}<span class="sr"> {w.url}</span></button>
        <button type="button" class="link-btn" onclick={() => ((loeschen = w), (frage = true))}>{t('webhook.delete')}<span class="sr"> {w.url}</span></button>
      </span>
    </li>
  {/each}
</ul>
<p><a class="btn primary" href={`${basis}/neu`}>{t('webhook.neu')}</a></p>

<h3 class="list-head">{t('webhook.deliveries')}</h3>
<Table label={t('webhook.deliveries')} columns={cols} liste="webhook.deliveries" {reload} />

<h3 class="list-head">{t('eingang_webhook.titel')}</h3>
<p class="quiet">{t('eingang_webhook.lead')}</p>
{#if eingang}
  <dl class="kv">
    <div><dt>{t('eingang_webhook.adresse')}</dt><dd><code>{eingang.url}</code> <button type="button" class="link-btn" onclick={() => kopieren(eingang!.url)}>{t('aktion.kopieren')}</button></dd></div>
    <div><dt>{t('eingang_webhook.seit')}</dt><dd>{datum(eingang.rotated_at ?? eingang.created_at, true)}</dd></div>
  </dl>
  {#if eingang.failed_attempts.length}
    <h4>{t('eingang_webhook.fehlversuche')}</h4>
    <ul class="rows">{#each eingang.failed_attempts as f, i (i)}<li class="row static"><span class="row-label">{datum(f.at, true)}</span><span class="row-value">{f.reason}</span></li>{/each}</ul>
  {/if}
{/if}
<p><button type="button" class="btn" onclick={() => tun(async () => {
  const r = await command('inbox_webhook.create', {})
  geheim = { was: r.url, wert: r.secret }
})}>{t(eingang ? 'eingang_webhook.rotieren' : 'inbox_webhook.create')}</button></p>

{#if s[4] === 'neu'}
  <Sheet title={t('webhook.neu')} close={basis} trail={[[t('konto.titel'), '#/konto/automatisierung'], [t('schnittstellen.titel'), basis]]}>
    {#if neu}
      <p>{t('webhook.geheim', { was: url })}</p>
      <div class="secret"><code data-testid="geheimnis">{neu}</code><button type="button" class="btn" onclick={() => kopieren(neu!)}>{t('aktion.kopieren')}</button></div>
      <p class="quiet">{t('webhook.pruefen')}</p>
    {:else}
      <form id="webhook-form" onsubmit={anlegen}>
        <div class="field"><label for="w-url">{t('webhook.url')}</label><input id="w-url" type="url" bind:value={url} required placeholder="https://example.com/hooks/decuma" autocomplete="off" /></div>
        <fieldset>
          <legend>{t('webhook.ereignisse')}</legend>
          {#each typen as x (x.type)}<label class="check"><input type="checkbox" value={x.type} bind:group={ereignisse} /><span><span class="mono">{x.type}</span> <span class="quiet">{x.description}</span></span></label>{/each}
        </fieldset>
        <div class="field"><label for="w-b">{t('webhook.beschreibung')}</label><input id="w-b" bind:value={beschreibung} autocomplete="off" /></div>
        <Refusal error={fehler} />
      </form>
    {/if}
    {#snippet foot()}
      {#if neu}<a class="btn primary" href={basis}>{t('aktion.fertig')}</a>
      {:else}<a class="btn" href={basis}>{t('aktion.abbrechen')}</a><button class="btn primary" form="webhook-form" disabled={!ereignisse.length}>{t('webhook.create')}</button>{/if}
    {/snippet}
  </Sheet>
{/if}

<Confirm
  bind:open={frage}
  title={t('webhook.loeschen.frage', { url: loeschen?.url ?? '' })}
  action={t('webhook.delete')}
  onconfirm={async () => {
    await command('webhook.delete', { webhook_id: loeschen!.webhook_id })
    laden()
  }}
>
  <p>{t('webhook.loeschen.folge')}</p>
</Confirm>
