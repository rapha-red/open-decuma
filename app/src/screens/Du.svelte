<script lang="ts">
  // Konto > Du: Persönliche Daten, Sprache, Sicherheit, each a row that opens its sheet; "Abmelden" once.
  // Deleting the Account lives here (#/konto/du/loeschen), so it stays reachable without a Mandant.
  import { command } from '../lib/api'
  import { app, abgemeldet, verwaltet } from '../lib/app.svelte'
  import { t, lang, setLang, datum, type Lang } from '../lib/i18n.svelte'
  import type { Key } from '../lib/strings'
  import { go, seg } from '../lib/router.svelte'
  import { toast } from '../lib/toast.svelte'
  import Icon from '../lib/Icon.svelte'
  import Sheet from '../lib/Sheet.svelte'
  import Refusal from '../lib/Refusal.svelte'
  import Confirm from '../lib/Confirm.svelte'
  import Sicherheit from './Sicherheit.svelte'
  import Meldewege from './Meldewege.svelte'

  const basis = '#/konto/du'
  const trail: [string, string][] = [[t('konto.titel'), '#/konto'], [t('konto.tab.du'), basis]]
  const s = $derived(seg())
  let anzeigename = $state(app.account?.display_name ?? '')
  let sprache = $state<Lang>(lang())
  let nutzung = $state(app.account?.usage ?? 'unternehmen')
  let error = $state<unknown>(null)

  async function speichern(e: SubmitEvent, payload: { display_name?: string; language?: Lang; usage?: typeof nutzung }) {
    e.preventDefault()
    error = null
    try {
      if (payload.usage) await command('account.set_usage', { usage: payload.usage })
      else await command('account.set_data', { display_name: payload.display_name, language: payload.language })
      if (app.account) Object.assign(app.account, payload)
      if (payload.language) setLang(payload.language)
      toast(t('toast.gespeichert'))
      go('/konto/du')
    } catch (err) {
      error = err
    }
  }

  let loeschFrage = $state(false)
  async function accountLoeschen(passwort: string) {
    await command('account.delete', { password: passwort })
    abgemeldet()
    go('/anmelden')
  }

  async function abmelden() {
    await command('session.sign_out', {}).catch(() => {})
    abgemeldet()
    go('/anmelden')
  }
  const rows = $derived([
    ['daten', t('du.daten'), app.account?.display_name || app.account?.email || ''],
    ['sprache', t('du.sprache'), lang() === 'de' ? 'Deutsch' : 'English'],
    ['nutzung', t('du.nutzung'), t(`ob.nutzung.${app.account?.usage ?? 'unternehmen'}` as Key)],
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
    {#each app.account.rechtstexte as r (r.kind)}
      <li class="quiet">{t('du.rechtstexte.wert', { name: t(`rt.${r.kind}` as 'rt.agb'), v: r.version, d: datum(r.accepted_at.slice(0, 10)) })}</li>
    {/each}
  </ul>
{/if}
<p class="unten">
  <button type="button" class="btn" onclick={abmelden}>{t('du.abmelden')}</button>
  <span class="links">
    {#if app.mandant && verwaltet()}<a class="quiet" href="#/konto/unternehmen/daten">{t('du.daten_link')}</a>{/if}
    <a class="quiet" href={`${basis}/loeschen`}>{t('du.loeschen')}</a>
  </span>
</p>

{#if s[2] === 'daten'}
  <Sheet title={t('du.daten')} close={basis} {trail}>
    <form id="du-daten" onsubmit={(e) => speichern(e, { display_name: anzeigename.trim() })}>
      <div class="field"><label for="d-name">{t('feld.dein_name')}</label><input id="d-name" bind:value={anzeigename} autocomplete="name" /></div>
      <div class="field"><span class="label">{t('feld.email')}</span><p>{app.account?.email}</p></div>
      <Refusal {error} />
    </form>
    {#snippet foot()}<a class="btn" href={basis}>{t('aktion.abbrechen')}</a><button class="btn primary" form="du-daten">{t('aktion.speichern')}</button>{/snippet}
  </Sheet>
{:else if s[2] === 'sprache'}
  <Sheet title={t('du.sprache')} close={basis} {trail}>
    <form id="du-sprache" onsubmit={(e) => speichern(e, { language: sprache })}>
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
    <form id="du-nutzung" onsubmit={(e) => speichern(e, { usage: nutzung })}>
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
{:else if s[2] === 'loeschen'}
  <Sheet title={t('du.loeschen')} close={basis} {trail}>
    <p>{t('du.loeschen.text')}</p>
    {#if app.mandanten.length}
      <ul class="plain" data-testid="loeschen-mandanten">{#each app.mandanten as m (m.mandant_id)}<li>{m.display_name}</li>{/each}</ul>
      {#if app.mandant && verwaltet()}<p>{t('du.loeschen.export')} <a href="#/konto/unternehmen/daten">{t('du.daten_link')}</a></p>{/if}
    {:else}
      <p class="quiet">{t('du.loeschen.keine')}</p>
    {/if}
    <p class="quiet">{t('daten.pflicht')}</p>
    {#snippet foot()}<a class="btn" href={basis}>{t('aktion.abbrechen')}</a><button type="button" class="btn primary" onclick={() => (loeschFrage = true)}>{t('du.loeschen')}</button>{/snippet}
  </Sheet>
{/if}

<Confirm bind:open={loeschFrage} title={t('daten.account.frage')} action={t('daten.account.aktion')} passwort onconfirm={accountLoeschen}>
  <p>{t('daten.account.was')}</p>
  <ul class="plain">{#each app.mandanten as m (m.mandant_id)}<li>{m.display_name}</li>{/each}</ul>
  <p class="quiet">{t('daten.pflicht')}</p>
</Confirm>

<style>
  .unten {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: var(--s3) var(--s5);
    margin-top: var(--s5);
  }
  .links {
    display: flex;
    flex-wrap: wrap;
    gap: var(--s2) var(--s5);
  }
</style>
