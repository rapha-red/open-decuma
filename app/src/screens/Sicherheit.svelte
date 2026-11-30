<script lang="ts">
  // Konto > Du > Sicherheit: Passwort, Zweiter Faktor with Wiederherstellungscodes, Aktive
  // Sitzungen. Each part rests as one line; one flow is open at a time, inside the sheet.
  import { untrack } from 'svelte'
  import qrcode from 'qrcode-generator'
  import { command, type Schemas } from '../lib/api'
  import { liste } from '../lib/liste'
  import { app, abgemeldet } from '../lib/app.svelte'
  import { t, datum } from '../lib/i18n.svelte'
  import { go } from '../lib/router.svelte'
  import { toast } from '../lib/toast.svelte'
  import Sheet from '../lib/Sheet.svelte'
  import Passwort from '../lib/Passwort.svelte'
  import Refusal from '../lib/Refusal.svelte'
  import Confirm from '../lib/Confirm.svelte'

  // `einrichtung` (#/einrichtung/zweiter-faktor): only the set-up of the second factor, started at
  // once with the password of the step before, without a way out; called when the codes are saved.
  let { close = '', trail = [], einrichtung, passwort: start = '' }: { close?: string; trail?: [string, string][]; einrichtung?: () => void; passwort?: string } = $props()

  type Flow = 'passwort' | 'einrichten' | 'scannen' | 'codes' | 'neue_codes' | 'aus' | null
  let offen = $state<Flow>(null)
  let pw = $state('')
  let neuesPw = $state('')
  let code = $state('')
  let faktor = $state<{ secret: string; otpauth_url: string } | null>(null)
  let codes = $state<string[]>([])
  let gesichert = $state(false)
  let error = $state<unknown>(null)
  let busy = $state(false)
  let sitzungen = $state<Schemas['SitzungInfo'][]>([])
  let ueberall = $state(false)
  const aktiv = $derived(!!app.account?.zweiter_faktor_aktiv)

  const ladeSitzungen = () => liste<Schemas['SitzungInfo']>('session.list', { pro: 500 }).then((r) => (sitzungen = r.rows))
  untrack(() => {
    if (!einrichtung) return ladeSitzungen()
    offen = 'einrichten'
    pw = start
    if (start)
      command('account.second_factor.set_up', { password: start }).then(
        (f) => ((faktor = f), (offen = 'scannen')),
        (e) => (error = e),
      )
  })

  function oeffnen(f: Flow) {
    offen = f
    pw = neuesPw = code = ''
    error = null
    gesichert = false
  }

  async function run(e: SubmitEvent, fn: () => Promise<void>) {
    e.preventDefault()
    busy = true
    error = null
    try {
      await fn()
    } catch (err) {
      error = err
    } finally {
      busy = false
    }
  }

  const qr = $derived.by(() => {
    if (!faktor) return ''
    const q = qrcode(0, 'M')
    q.addData(faktor.otpauth_url)
    q.make()
    // ISO/IEC 18004: a quiet zone of four modules.
    return q.createSvgTag({ cellSize: 4, margin: 16, scalable: true })
  })

  const neueCodes = async () => {
    codes = (await command('account.generate_recovery_codes', { password: pw })).codes
    offen = 'codes'
  }

  function speichernAlsDatei() {
    const a = document.createElement('a')
    a.href = URL.createObjectURL(new Blob([codes.join('\n') + '\n'], { type: 'text/plain' }))
    a.download = 'decuma-wiederherstellungscodes.txt'
    a.click()
    URL.revokeObjectURL(a.href)
  }
  const kopieren = async (text: string) => {
    await navigator.clipboard.writeText(text)
    toast(t('toast.kopiert'))
  }

  async function beenden(s: Schemas['SitzungInfo']) {
    await command('session.end', { session_id: s.session_id })
    if (s.diese) {
      abgemeldet()
      return go('/anmelden')
    }
    toast(t('sitzungen.beendet'))
    ladeSitzungen()
  }
</script>

{#if einrichtung}
  {@render faktorTeil()}
{:else}
<Sheet title={t('du.sicherheit')} {close} {trail}>
  <section aria-labelledby="pw-h" class="part">
    <h3 id="pw-h">{t('feld.passwort')}</h3>
    {#if offen === 'passwort'}
      <form onsubmit={(e) => run(e, async () => {
        await command('account.update_password', { password: pw, new_password: neuesPw })
        toast(t('passwort.geaendert'))
        offen = null
      })}>
        <Passwort id="pw-alt" label={t('feld.aktuelles_passwort')} bind:value={pw} autocomplete="current-password" />
        <Passwort id="pw-neu" label={t('feld.neues_passwort')} bind:value={neuesPw} autocomplete="new-password" regel invalid={!!error} />
        <Refusal {error} />
        <div class="actions"><button type="button" class="btn" onclick={() => oeffnen(null)}>{t('aktion.abbrechen')}</button><button class="btn primary" disabled={busy}>{t('passwort.speichern')}</button></div>
      </form>
    {:else}
      <div class="rest"><span class="quiet">{t('passwort.rest')}</span><button type="button" class="btn" onclick={() => oeffnen('passwort')}>{t('aktion.aendern')}</button></div>
    {/if}
  </section>

  {@render faktorTeil()}

  <section aria-labelledby="sitzungen-h" class="part">
    <h3 id="sitzungen-h">{t('sitzungen.titel')}</h3>
    <ul class="rows">
      {#each sitzungen as s (s.session_id)}
        <li class="row static" data-sitzung={s.session_id}>
          <span class="row-label">{s.diese ? t('sitzungen.dieses') : (s.address ?? t('sitzungen.anderes'))}</span>
          <span class="row-value quiet">{t('sitzungen.seit', { datum: datum(s.created_at, true) })}</span>
          <button type="button" class="btn" onclick={() => beenden(s)}>{t('sitzungen.abmelden')}<span class="sr"> {datum(s.created_at, true)}</span></button>
        </li>
      {/each}
    </ul>
    <button type="button" class="btn" onclick={() => (ueberall = true)}>{t('sitzungen.ueberall')}</button>
  </section>
  <p><a href="#/konto/automatisierung/schnittstellen/schluessel">{t('schluessel.titel')}</a> · <a href="#/konto/du/loeschen">{t('daten.account.aktion')}</a></p>
</Sheet>
{/if}

{#snippet faktorTeil()}
  <section aria-labelledby={einrichtung ? undefined : 'faktor-h'} aria-label={einrichtung ? t('faktor.titel') : undefined} class="part">
    {#if !einrichtung}<h3 id="faktor-h">{t('faktor.titel')}</h3>{/if}
    {#if offen === 'einrichten' || offen === 'neue_codes' || offen === 'aus'}
      <form onsubmit={(e) => run(e, async () => {
        if (offen === 'einrichten') {
          faktor = await command('account.second_factor.set_up', { password: pw })
          offen = 'scannen'
        } else if (offen === 'neue_codes') await neueCodes()
        else {
          await command('account.second_factor.disable', { password: pw })
          if (app.account) app.account.zweiter_faktor_aktiv = false
          toast(t('faktor.aus.ok'))
          offen = null
        }
      })}>
        <p>{t(offen === 'einrichten' ? 'faktor.einrichten.pw' : offen === 'neue_codes' ? 'faktor.neue_codes.folge' : 'faktor.aus.folge')}</p>
        <Passwort id="faktor-pw" label={t('feld.passwort')} bind:value={pw} autocomplete="current-password" invalid={!!error} />
        <Refusal {error} />
        <div class="actions">{#if !einrichtung}<button type="button" class="btn" onclick={() => oeffnen(null)}>{t('aktion.abbrechen')}</button>{/if}<button class="btn primary" disabled={busy}>{t('aktion.weiter')}</button></div>
      </form>
    {:else if offen === 'scannen' && faktor}
      <p>{t('faktor.scannen')}</p>
      <p class="otp-link"><a class="btn" href={faktor.otpauth_url}>{t('faktor.oeffnen')}</a></p>
      <div class="qr-row">
        <div class="qr" role="img" aria-label={t('faktor.qr.alt')}>{@html qr}</div>
        <div>
          <p class="quiet">{t('faktor.schluessel')}</p>
          <p><code data-testid="totp-geheimnis">{faktor.secret}</code></p>
          <button type="button" class="btn" onclick={() => kopieren(faktor!.secret)}>{t('aktion.kopieren')}</button>
        </div>
      </div>
      <form onsubmit={(e) => run(e, async () => {
        await command('account.second_factor.confirm', { code })
        if (app.account) app.account.zweiter_faktor_aktiv = true
        await neueCodes()
      })}>
        <div class="field row">
          <label for="faktor-code">{t('code.label')}</label>
          <input id="faktor-code" autocomplete="one-time-code" inputmode="numeric" bind:value={code} required aria-invalid={!!error || undefined} />
        </div>
        <Refusal {error} />
        <div class="actions">{#if !einrichtung}<button type="button" class="btn" onclick={() => oeffnen(null)}>{t('aktion.abbrechen')}</button>{/if}<button class="btn primary" disabled={busy}>{t('code.aktion')}</button></div>
      </form>
    {:else if offen === 'codes'}
      <p>{t('codes.text')}</p>
      <ol class="codes" data-testid="codes">{#each codes as c (c)}<li><code>{c}</code></li>{/each}</ol>
      <div class="actions left">
        <button type="button" class="btn" onclick={() => kopieren(codes.join('\n'))}>{t('aktion.kopieren')}</button>
        <button type="button" class="btn" onclick={speichernAlsDatei}>{t('codes.datei')}</button>
      </div>
      <label class="check"><input type="checkbox" bind:checked={gesichert} /><span>{t('codes.gesichert')}</span></label>
      {#if !gesichert}<p class="quiet" id="codes-fehlt">{t('codes.fehlt')}</p>{/if}
      <button type="button" class="btn primary" disabled={!gesichert} aria-describedby={gesichert ? undefined : 'codes-fehlt'} onclick={() => (einrichtung ? einrichtung() : ((offen = null), (codes = [])))}>{t(einrichtung ? 'aktion.weiter' : 'aktion.fertig')}</button>
    {:else if aktiv}
      <div class="rest">
        <span class="quiet">{t('faktor.aktiv')}</span>
        <span class="actions left">
          <button type="button" class="btn" onclick={() => oeffnen('neue_codes')}>{t('faktor.neue_codes')}</button>
          <button type="button" class="btn" onclick={() => oeffnen('aus')}>{t('faktor.aus')}</button>
        </span>
      </div>
    {:else}
      <div class="rest"><span class="quiet">{t('faktor.rest')}</span><button type="button" class="btn" onclick={() => oeffnen('einrichten')}>{t('faktor.einrichten')}</button></div>
    {/if}
  </section>
{/snippet}

<Confirm
  bind:open={ueberall}
  title={t('sitzungen.ueberall.frage')}
  action={t('sitzungen.ueberall')}
  onconfirm={async () => {
    await command('session.end_all', {})
    abgemeldet()
    go('/anmelden')
  }}
>
  <p>{t('sitzungen.ueberall.folge')}</p>
</Confirm>
