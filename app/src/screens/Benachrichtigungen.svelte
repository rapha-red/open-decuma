<script lang="ts">
  // The notification centre behind the bell: the same occasions that go out by e-mail and push,
  // each with its link. Opening one marks it read.
  import { command, query, type Schemas } from '../lib/api'
  import { glocke } from '../lib/app.svelte'
  import { t, datum } from '../lib/i18n.svelte'
  import { go } from '../lib/router.svelte'
  import type { Key } from '../lib/strings'
  import { pushStand } from '../lib/push'
  import Refusal from '../lib/Refusal.svelte'
  import { tip } from '../lib/tip'
  import Crumbs from '../lib/Crumbs.svelte'
  import Empty from '../lib/Empty.svelte'

  let liste = $state<Schemas['Benachrichtigung'][] | null>(null)
  let error = $state<unknown>(null)
  const laden = () =>
    query('benachrichtigung.liste', { sortierung: '-erstellt_am', pro_seite: 100 }).then(
      (r) => (liste = r.zeilen),
      (e) => (error = e),
    )
  laden()
  const stand = pushStand()

  async function oeffnen(n: Schemas['Benachrichtigung']) {
    if (!n.gelesen) await command('benachrichtigung.gelesen', { ids: [n.benachrichtigung_id] }).catch(() => {})
    glocke()
    if (n.link) go(n.link)
    else laden()
  }
  async function alleGelesen() {
    await command('benachrichtigung.gelesen', {}).catch((e) => (error = e))
    glocke()
    laden()
  }
</script>

<section class="page">
  <Crumbs trail={[[t('nav.startseite'), '#/startseite']]} current={t('nt.titel')} />
  <div class="page-head">
    <h1>{t('nt.titel')}</h1>
    <p><a href="#/konto/du/benachrichtigungen">{t('nt.einstellungen')}</a></p>
  </div>
  <Refusal {error} />
  {#if liste && !liste.length}
    <Empty title={t('nt.leer.titel')} text={t('nt.leer.text')} />
  {:else if liste}
    <ul class="rows meldungen">
      {#each liste as n (n.benachrichtigung_id)}
        <li class:ungelesen={!n.gelesen} data-testid="benachrichtigung">
          <span class="status" class:attn={!n.gelesen} use:tip={t(`nt.anlass.${n.anlass}.tip` as Key)}>{t(`nt.anlass.${n.anlass}` as Key)}</span>
          <span class="was"><button type="button" class="link-btn" onclick={() => oeffnen(n)}>{n.text}</button><span class="quiet wann"><span class="sep">&nbsp;·&nbsp;</span>{datum(n.erstellt_am, true)}</span>{#if !n.gelesen}<span class="sr"> ({t('nt.ungelesen')})</span>{/if}</span>
          <button type="button" class="btn" onclick={() => oeffnen(n)}>{t('nt.oeffnen')}<span class="sr"> {n.text}</span></button>
        </li>
      {/each}
    </ul>
    {#if liste.some((n) => !n.gelesen)}<p><button type="button" class="btn" onclick={alleGelesen}>{t('nt.alle_gelesen')}</button></p>{/if}
  {/if}
  {#if stand !== 'erlaubt'}
    <p class="quiet">{t(`pu.hinweis.${stand}` as Key)} <a href="#/konto/du/benachrichtigungen">{t('nt.einstellungen')}</a></p>
  {/if}
</section>

<style>
  .meldungen > li {
    display: grid;
    grid-template-columns: 170px minmax(0, 1fr) auto;
    gap: var(--s1) var(--s4);
    align-items: center;
    min-height: 56px;
    padding: var(--s2) 0;
    border-bottom: var(--hairline);
  }
  .meldungen .was {
    min-width: 0;
  }
  .meldungen li.ungelesen .link-btn {
    font-weight: var(--fw-semibold);
  }
  @media (max-width: 760px) {
    .meldungen > li {
      grid-template-columns: minmax(0, 1fr) auto;
    }
    .meldungen .was {
      grid-column: 1 / -1;
      grid-row: 1;
    }
    .wann {
      display: block;
    }
    .sep {
      display: none;
    }
  }
</style>
