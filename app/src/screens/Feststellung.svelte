<script lang="ts">
  // Feststellungserklärung of a Personengesellschaft (#132), announced only: what it will cover,
  // what works today and what it will need (kb jahresabschluss/feststellungserklaerung-
  // personengesellschaft.md). No figure is computed and no Meldung of this kind exists.
  import { t } from '../lib/i18n.svelte'
  import type { Key } from '../lib/strings'
  import Crumbs from '../lib/Crumbs.svelte'
  import Naechster from '../lib/Naechster.svelte'

  let { jahr }: { jahr: number } = $props()
  const TEILE = ['gesamthand', 'ergaenzung', 'vorab', 'sonder'] as const
</script>

<section class="page" data-testid="feststellung">
  <Crumbs trail={[[t('nav.steuern'), '#/steuern/meldungen']]} current={t('fe.titel', { jahr })} />
  <header class="kopf">
    <span class="status">{t('fe.bald')}</span>
    <h2>{t('fe.titel', { jahr })}</h2>
  </header>
  <Naechster text={t('fe.ns')} />

  <h3 class="label">{t('fe.warum')}</h3>
  <p>{t('fe.warum.v')}</p>
  <h3 class="label">{t('fe.was')}</h3>
  <ol class="teile">
    {#each TEILE as x (x)}<li><strong>{t(`fe.t.${x}` as Key)}</strong> <span class="quiet">{t(`fe.t.${x}.v` as Key)}</span></li>{/each}
  </ol>
  <h3 class="label">{t('fe.braucht')}</h3>
  <p>{t('fe.braucht.v')}</p>
  <h3 class="label">{t('fe.form')}</h3>
  <p>{t('fe.form.v')}</p>
  <h3 class="label">{t('fe.frist')}</h3>
  <p>{t('fe.frist.v')}</p>
  <h3 class="label">{t('fe.heute')}</h3>
  <p>{t('fe.heute.v')}</p>
</section>

<style>
  .page {
    max-width: 760px;
  }
  .teile {
    padding-left: var(--s5);
  }
  .teile li {
    margin-bottom: var(--s2);
  }
</style>
