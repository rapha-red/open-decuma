<script lang="ts">
  // Konto > Du: Persönliche Daten, Sprache, Sicherheit, each a row that opens its sheet; "Abmelden" once.
  import { command } from '../lib/api'
  import { app, abgemeldet, verwaltet } from '../lib/app.svelte'
  import { t, lang, setLang, datum, type Lang } from '../lib/i18n.svelte'
  import type { Key } from '../lib/strings'
  import { go, seg } from '../lib/router.svelte'
  import { toast } from '../lib/toast.svelte'
  import Icon from '../lib/Icon.svelte'
  import Sheet from '../lib/Sheet.svelte'
  import Refusal from '../lib/Refusal.svelte'
  import Sicherheit from './Sicherheit.svelte'
  import Meldewege from './Meldewege.svelte'

  const basis = '#/konto/du'
  const trail: [string, string][] = [[t('konto.titel'), '#/konto'], [t('konto.tab.du'), basis]]
  const s = $derived(seg())
  let anzeigename = $state(app.account?.anzeigename ?? '')
  let sprache = $state<Lang>(lang())
  let nutzung = $state(app.account?.nutzung ?? 'unternehmen')
  let error = $state<unknown>(null)

  async function speichern(e: SubmitEvent, payload: { anzeigename?: string; sprache?: Lang; nutzung?: typeof nutzung }) {
    e.preventDefault()
    error = null
    try {
      if (payload.nutzung) await command('account.nutzung_setzen', { nutzung: payload.nutzung })
      else await command('account.daten_setzen', payload)
      if (app.account) Object.assign(app.account, payload)
      if (payload.sprache) setLang(payload.sprache)
      toast(t('toast.gespeichert'))
      go('/konto/du')
    } catch (err) {
      error = err
    }
  }

  async function abmelden() {
    await command('sitzung.abmelden', {}).catch(() => {})
    abgemeldet()
    go('/anmelden')
  }
  const rows = $derived([
    ['daten', t('du.daten'), app.account?.anzeigename || app.account?.email || ''],
    ['sprache', t('du.sprache'), lang() === 'de' ? 'Deutsch' : 'English'],
    ['nutzung', t('du.nutzung'), t(`ob.nutzung.${app.account?.nutzung ?? 'unternehmen'}` as Key)],
    ['benachrichtigungen', t('du.benachrichtigungen'), t('du.benachrichtigungen.wert')],
    ['sicherheit', t('du.sicherheit'), app.account?.zweiter_faktor_aktiv ? t('du.sicherheit.mit') : t('du.sicherheit.ohne')],
  ])
</script>

<ul class="rows">
  {#each rows as [k, label, wert] (k)}
    <li><a class="row" href={`${basis}/${k}`}><span class="row-label">{label}</span><span class="row-value">{wert}</span><Icon name="right" size={16} /></a></li>
  {/each}
</ul>
{#if app.account?.rechtstexte?.length}
  <h2>{t('du.rechtstexte')}</h2>
  <ul class="plain">
    {#each app.account.rechtstexte as r (r.art)}
      <li class="quiet">{t('du.rechtstexte.wert', { name: t(`rt.${r.art}` as 'rt.agb'), v: r.version, d: datum(r.angenommen_am.slice(0, 10)) })}</li>
    {/each}
  </ul>
{/if}
<p><button type="button" class="btn" onclick={abmelden}>{t('du.abmelden')}</button></p>
{#if verwaltet()}
  <p class="quiet small"><a href="#/konto/unternehmen/daten">{t('du.daten_link')}</a></p>
{/if}

{#if s[2] === 'daten'}
  <Sheet title={t('du.daten')} close={basis} {trail}>
    <form id="du-daten" onsubmit={(e) => speichern(e, { anzeigename: anzeigename.trim() })}>
      <div class="field"><label for="d-name">{t('feld.dein_name')}</label><input id="d-name" bind:value={anzeigename} autocomplete="name" /></div>
      <div class="field"><span class="label">{t('feld.email')}</span><p>{app.account?.email}</p></div>
      <Refusal {error} />
    </form>
    {#snippet foot()}<a class="btn" href={basis}>{t('aktion.abbrechen')}</a><button class="btn primary" form="du-daten">{t('aktion.speichern')}</button>{/snippet}
  </Sheet>
{:else if s[2] === 'sprache'}
  <Sheet title={t('du.sprache')} close={basis} {trail}>
    <form id="du-sprache" onsubmit={(e) => speichern(e, { sprache })}>
      <fieldset class="choice">
        <legend>{t('du.sprache.frage')}</legend>
        <label class="option" class:on={sprache === 'de'}><input type="radio" name="sprache" value="de" bind:group={sprache} /><span lang="de">Deutsch</span></label>
        <label class="option" class:on={sprache === 'en'}><input type="radio" name="sprache" value="en" bind:group={sprache} /><span lang="en">English</span></label>
      </fieldset>
      <Refusal {error} />
    </form>
    {#snippet foot()}<a class="btn" href={basis}>{t('aktion.abbrechen')}</a><button class="btn primary" form="du-sprache">{t('aktion.speichern')}</button>{/snippet}
  </Sheet>
{:else if s[2] === 'nutzung'}
  <Sheet title={t('du.nutzung')} close={basis} {trail}>
    <form id="du-nutzung" onsubmit={(e) => speichern(e, { nutzung })}>
      <fieldset class="choice">
        <legend>{t('du.nutzung.frage')}</legend>
        {#each ['unternehmen', 'haushalt', 'mehrere'] as const as k (k)}
          <label class="option" class:on={nutzung === k}><input type="radio" name="nutzung" value={k} bind:group={nutzung} /><span>{t(`ob.nutzung.${k}` as Key)}</span></label>
        {/each}
      </fieldset>
      <Refusal {error} />
    </form>
    {#snippet foot()}<a class="btn" href={basis}>{t('aktion.abbrechen')}</a><button class="btn primary" form="du-nutzung">{t('aktion.speichern')}</button>{/snippet}
  </Sheet>
{:else if s[2] === 'benachrichtigungen'}
  <Meldewege close={basis} {trail} />
{:else if s[2] === 'sicherheit'}
  <Sicherheit close={basis} {trail} />
{/if}
