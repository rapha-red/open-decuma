<script lang="ts" module>
  import type { Karte } from '../lib/belege.svelte'
  // The result cards stay while a Vorgang opened from them is shown and closed again.
  let karten = $state<Karte[]>([])
</script>

<script lang="ts">
  // The scanning view, the one way in for documents. Phone: the camera in the browser with hints
  // while aiming and a manual release (ADR 0053); without camera access the system camera through
  // a file input with capture and the upload. The page strip (tap a page, move it forward or back, remove it),
  // "Weitere Seite", "Neuer Beleg", "Fertig". Wide screens: one drop area; several pictures dropped
  // in one go are the pages of one Beleg, every other file is a Beleg of its own. Nothing is sent
  // before "Fertig".
  import { MediaQuery } from 'svelte/reactivity'
  import { t } from '../lib/i18n.svelte'
  import { privat } from '../lib/app.svelte'
  import { query } from '../lib/api'
  import { hinweis, type Hinweis, type Limits } from '../lib/aufnahme'
  import type { Key } from '../lib/strings'
  import { toast } from '../lib/toast.svelte'
  import { ablage } from '../lib/startseite.svelte'
  import { liefern, neueKarte, ARTEN } from '../lib/belege.svelte'
  import Icon from '../lib/Icon.svelte'
  import Ergebnis from './Ergebnis.svelte'

  type Seite = { file: File; bild: string | null }
  const phone = new MediaQuery('max-width: 760px')
  // The strip: Belege being put together; the last one takes the next photo.
  let belege = $state<Seite[][]>([])
  let gewaehlt = $state<[number, number] | null>(null)
  let ziehen = $state(false)
  let busy = $state(false)
  let kamera: HTMLInputElement
  let datei: HTMLInputElement

  const bild = (f: File): Promise<string | null> =>
    f.type.startsWith('image/') && f.type !== 'image/heic'
      ? new Promise((ok) => {
          // A data URL, because the instance allows no blob: images.
          const r = new FileReader()
          r.onload = () => ok(r.result as string)
          r.onerror = () => ok(null)
          r.readAsDataURL(f)
        })
      : Promise.resolve(null)

  /** Pictures added in one go join the open Beleg; any other file is a Beleg of its own. */
  async function hinzu(files: FileList | File[] | null) {
    const neu = [...(files ?? [])]
    if (!neu.length) return
    if (!belege.length || (belege.at(-1)!.length && !belege.at(-1)![0].file.type.startsWith('image/'))) belege.push([])
    for (const f of neu) {
      const s = { file: f, bild: await bild(f) }
      if (f.type.startsWith('image/')) belege.at(-1)!.push(s)
      else if (!belege.at(-1)!.length) belege[belege.length - 1] = [s]
      else belege.push([s])
    }
    if (kamera) kamera.value = ''
    if (datei) datei.value = ''
  }

  function neuerBeleg() {
    if (belege.at(-1)?.length) belege.push([])
    gewaehlt = null
  }
  function verschieben(d: -1 | 1) {
    if (!gewaehlt) return
    const [b, i] = gewaehlt
    const j = i + d
    const seiten = belege[b]
    if (j < 0 || j >= seiten.length) return
    ;[seiten[i], seiten[j]] = [seiten[j], seiten[i]]
    gewaehlt = [b, j]
  }
  function entfernen() {
    if (!gewaehlt) return
    const [b, i] = gewaehlt
    belege[b].splice(i, 1)
    if (!belege[b].length) belege.splice(b, 1)
    gewaehlt = null
  }
  /** "Als getrennte Belege": every page of the open Beleg becomes a Beleg of its own. */
  function trennen() {
    belege = belege.filter((b) => b.length).flatMap((b) => b.map((s) => [s]))
    gewaehlt = null
  }

  // ---- the camera in the browser: live picture, a hint every 400 ms, the shutter takes the frame ----
  let video = $state<HTMLVideoElement>()
  let live = $state(false)
  let tipp = $state<Hinweis | null>(null)
  let grenzen: Limits | null = null
  $effect(() => {
    if (!phone.current || !video) return
    let strom: MediaStream | null = null
    let takt = 0
    let aus = false
    const probe = document.createElement('canvas')
    ;(async () => {
      try {
        grenzen = (await query('file.quality_limits', {})) as Limits
        strom = await navigator.mediaDevices.getUserMedia({ video: { facingMode: 'environment', width: { ideal: 3840 }, height: { ideal: 2160 } }, audio: false })
        if (aus) return strom.getTracks().forEach((t) => t.stop())
        video!.srcObject = strom
        await video!.play()
        live = true
        takt = window.setInterval(() => {
          if (!video!.videoWidth || !grenzen) return
          const f = 480 / Math.max(video!.videoWidth, video!.videoHeight)
          probe.width = Math.round(video!.videoWidth * f)
          probe.height = Math.round(video!.videoHeight * f)
          const c = probe.getContext('2d', { willReadFrequently: true })!
          c.drawImage(video!, 0, 0, probe.width, probe.height)
          tipp = hinweis(c.getImageData(0, 0, probe.width, probe.height), grenzen)
        }, 400)
      } catch {
        // No camera, no permission, or no getUserMedia: the system camera and the upload remain.
        live = false
      }
    })()
    return () => {
      aus = true
      clearInterval(takt)
      strom?.getTracks().forEach((t) => t.stop())
      live = false
    }
  })
  /** The shutter: the live frame as a JPEG page, or the system camera without live picture. */
  function ausloesen() {
    if (!live || !video?.videoWidth) return kamera.click()
    const c = document.createElement('canvas')
    c.width = video.videoWidth
    c.height = video.videoHeight
    c.getContext('2d')!.drawImage(video, 0, 0)
    c.toBlob((b) => b && hinzu([new File([b], `foto-${Date.now()}.jpg`, { type: 'image/jpeg' })]), 'image/jpeg', 0.92)
  }

  // Files dropped on the field of the Startseite arrive here once.
  if (ablage.dateien.length) {
    const d = ablage.dateien
    ablage.dateien = []
    hinzu(d)
  }
  // The address the Mandant receives Belege at, for "Forward from e-mail".
  let adresse = $state<string | null | undefined>(undefined)
  if (!privat()) query('email_inbound.get', {}).then((e) => (adresse = e.address ?? null), () => (adresse = null))
  const kopieren = async () => {
    await navigator.clipboard.writeText(adresse ?? '').catch(() => {})
    toast(t('toast.kopiert'))
  }

  const voll = $derived(belege.filter((b) => b.length))
  const seiten = $derived(voll.reduce((n, b) => n + b.length, 0))

  /** Submits every Beleg of the strip; the cards follow each one. */
  async function fertig() {
    busy = true
    const auftrag = voll.map((b) => b.map((s) => s.file))
    belege = []
    gewaehlt = null
    const laeufe = auftrag.map((seiten) => {
      karten.unshift(neueKarte(seiten[0].name, seiten.length))
      return liefern(karten[0], seiten)
    })
    await Promise.all(laeufe)
    busy = false
  }
</script>

<div class="scannen">
  <h1 class="sr">{t('scan.titel')}</h1>
  {#if !privat()}
    <div class="art" role="group" aria-label={t('scan.art')}>
      <button type="button" class="btn" aria-pressed="true">{t('scan.art.beleg')}</button>
      <a class="btn" href="#/einnahmen/rechnungen/hochladen">{t('scan.art.rechnung')}</a>
    </div>
  {/if}
  {#if phone.current}
    <div class="sucher" class:live>
      <!-- svelte-ignore a11y_media_has_caption -->
      <video bind:this={video} playsinline muted aria-label={t('k3.sucher')} hidden={!live}></video>
      {#if live}
        <p class="tipp" class:gut={tipp === 'gut'} role="status">{t(tipp ? (`k3.h.${tipp}` as Key) : 'scan.hinweis')}</p>
      {:else}
        <Icon name="kamera" size={40} />
        <p>{t('scan.hinweis')}</p>
      {/if}
    </div>
    {#if !live}<p class="quiet small" data-testid="ohne-kamera">{t('k3.ohne_kamera')}</p>{/if}
    <div class="ausloeser">
      <button type="button" class="btn" onclick={() => datei.click()}><Icon name="hochladen" size={18} />{t('scan.datei')}</button>
      <button type="button" class="shutter" onclick={ausloesen} aria-label={seiten ? t('scan.weitere_seite') : t('scan.foto')}><span></span></button>
      <button type="button" class="btn primary" disabled={!seiten || busy} onclick={fertig}>{t('aktion.fertig')}</button>
    </div>
    <p class="quiet center">{seiten ? t('scan.weitere_seite') : t('scan.foto')}</p>
  {:else}
    <div
      class="drop"
      class:ziehen
      role="region"
      aria-label={t('scan.ablegen')}
      ondragover={(e) => (e.preventDefault(), (ziehen = true))}
      ondragleave={() => (ziehen = false)}
      ondrop={(e) => {
        e.preventDefault()
        ziehen = false
        hinzu(e.dataTransfer?.files ?? null)
      }}
    >
      <Icon name="hochladen" size={28} />
      <h2>{t('scan.ablegen')}</h2>
      <p class="quiet">{t('scan.ablegen.zeile')}</p>
      <button type="button" class="btn primary" onclick={() => datei.click()}>{t('scan.dateien')}</button>
      <p class="quiet small">{t('scan.typen')}{#if !privat()}{' · '}<a href="#/eingang/neu">{t('scan.von_hand')}</a>{/if}</p>
    </div>
  {/if}
  <input bind:this={kamera} hidden type="file" accept="image/*" capture="environment" data-testid="kamera" onchange={(e) => hinzu(e.currentTarget.files)} />
  <input bind:this={datei} hidden type="file" multiple accept={ARTEN} data-testid="datei" onchange={(e) => hinzu(e.currentTarget.files)} />

  {#if voll.length}
    <section class="strip" aria-label={t('scan.streifen')}>
      {#each belege as b, bi (bi)}
        {#if b.length}
          <div class="strip-beleg">
            <h3>{t('scan.beleg_n', { n: voll.indexOf(b) + 1, seiten: b.length })}</h3>
            <ol>
              {#each b as s, i (s)}
                <li>
                  <button type="button" class="seite" aria-pressed={gewaehlt?.[0] === bi && gewaehlt?.[1] === i} onclick={() => (gewaehlt = gewaehlt?.[0] === bi && gewaehlt?.[1] === i ? null : [bi, i])}>
                    {#if s.bild}<img src={s.bild} alt="" />{:else}<Icon name="belege" size={28} />{/if}
                    <span>{t('scan.seite', { n: i + 1 })}<span class="sr"> {s.file.name}</span></span>
                  </button>
                </li>
              {/each}
            </ol>
          </div>
        {/if}
      {/each}
      {#if gewaehlt}
        <div class="actions left">
          <button type="button" class="btn" disabled={gewaehlt[1] === 0} onclick={() => verschieben(-1)}>{t('scan.vor')}</button>
          <button type="button" class="btn" disabled={gewaehlt[1] === belege[gewaehlt[0]].length - 1} onclick={() => verschieben(1)}>{t('scan.zurueck')}</button>
          <button type="button" class="btn" onclick={entfernen}>{t('scan.entfernen')}</button>
        </div>
      {/if}
      <div class="actions left">
        <button type="button" class="btn" onclick={neuerBeleg}>{t('scan.neuer_beleg')}</button>
        {#if !phone.current}
          {#if voll.some((b) => b.length > 1)}<button type="button" class="btn" onclick={trennen}>{t('scan.getrennt')}</button>{/if}
          <button type="button" class="btn primary" disabled={busy} onclick={fertig}>{t('scan.einreichen', { n: voll.length })}</button>
        {/if}
      </div>
    </section>
  {/if}

  {#if karten.length}
    <section class="karten" aria-label={t('scan.ergebnisse')}>
      {#each karten.filter((k) => !k.verworfen) as k (k.id)}<Ergebnis karte={k} />{/each}
    </section>
  {/if}

  {#if phone.current && !privat()}<p class="center"><a href="#/eingang/neu">{t('scan.von_hand')}</a></p>{/if}

  {#if !privat() && adresse !== undefined}
    <section class="mail" aria-labelledby="scan-mail">
      <h2 id="scan-mail" class="list-head">{t('scan.mail')}</h2>
      {#if adresse}
        <p class="quiet">{t('scan.mail.zeile')}</p>
        <div class="secret"><code data-testid="scan-adresse">{adresse}</code><button type="button" class="btn" onclick={kopieren}>{t('aktion.kopieren')}</button></div>
      {:else}
        <p class="quiet">{t('scan.mail.ohne')} <a href="#/konto/unternehmen/email">{t('scan.mail.einrichten')}</a></p>
      {/if}
    </section>
  {/if}
</div>

<style>
  .sucher.live {
    position: relative;
    padding: 0;
    overflow: hidden;
    min-height: 0;
  }
  .sucher video {
    display: block;
    width: 100%;
    max-height: 60vh;
    object-fit: cover;
  }
  .tipp {
    position: absolute;
    left: var(--s3);
    right: var(--s3);
    bottom: var(--s3);
    padding: var(--s2) var(--s3);
    border-radius: var(--r);
    background: var(--ink);
    color: var(--accent-ink);
  }
  .tipp.gut {
    background: var(--accent);
  }
</style>
