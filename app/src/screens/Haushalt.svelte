<script lang="ts">
  // Konto > Unternehmen > Haushalt: the Personen, Kinder and Betriebe of a household, each Betrieb
  // with the Person it belongs to. Kinder are changed in the interview, Personen and Betriebe in
  // their own sheets.
  import { t } from '../lib/i18n.svelte'
  import type { MandantInfo } from '../lib/mandant'
  import { est, laden, pfad } from '../lib/est.svelte'
  import Sheet from '../lib/Sheet.svelte'

  let { info }: { info: MandantInfo } = $props()
  laden()
  const kinder = $derived(est.e?.stamm.filter((s) => s.art === 'kind').map((s) => (s.werte as { name: string }).name) ?? [])
  const person = (id: string | null | undefined) => info.personen.find((p) => p.id === id)
</script>

<Sheet title={t('hh.titel')} close="#/konto/unternehmen" trail={[[t('nav.konto'), '#/konto/unternehmen']]}>
  <h3>{t('hh.personen')}</h3>
  <ul class="plain" data-testid="hh-personen">{#each info.personen as p (p.id)}<li>{p.vorname} {p.nachname}</li>{/each}</ul>
  <p class="small"><a href="#/konto/unternehmen/personen">{t('hh.personen.aendern')}</a></p>
  <h3>{t('hh.kinder')}</h3>
  <ul class="plain" data-testid="hh-kinder">{#each kinder as k (k)}<li>{k}</li>{:else}<li class="quiet">{t('wert.keine')}</li>{/each}</ul>
  <p class="small"><a href={pfad('kinder')}>{t('hh.kinder.aendern')}</a></p>
  <h3>{t('hh.betriebe')}</h3>
  <ul class="plain" data-testid="hh-betriebe">{#each info.betriebe as b (b.id)}{@const p = person(b.person_id)}<li>{b.bezeichnung}{#if p}<span class="quiet">, {p.vorname} {p.nachname}</span>{/if}</li>{:else}<li class="quiet">{t('wert.keine')}</li>{/each}</ul>
  <p class="small"><a href="#/konto/unternehmen/betriebe">{t('hh.betriebe.aendern')}</a></p>
</Sheet>

<style>
  .plain {
    list-style: none;
    margin: 0;
    padding: 0;
  }
  .plain li {
    padding: var(--s2) 0;
    border-bottom: var(--hairline);
  }
</style>
