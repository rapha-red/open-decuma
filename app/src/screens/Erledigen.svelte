<script lang="ts">
  // "Zu erledigen": the open Vorgänge, Rückfragen first with their typed answers one tap away. An
  // answer that completes the Vorschlag books at once and the toast offers "Rückgängig".
  import { command, query, type Schemas } from '../lib/api'
  import { zaehlen } from '../lib/app.svelte'
  import { t } from '../lib/i18n.svelte'
  import { href } from '../lib/router.svelte'
  import { toast } from '../lib/toast.svelte'
  import { geld, type Vorgang } from '../lib/buch'
  import type { Key } from '../lib/strings'
  import Refusal from '../lib/Refusal.svelte'
  import Empty from '../lib/Empty.svelte'

  type Z = Schemas['Vorgangszeile']
  let zeilen = $state<Z[] | null>(null)
  let fragen = $state<Record<string, Vorgang>>({})
  let error = $state<unknown>(null)
  const schritt = (z: Z) => (typeof z.naechster_schritt === 'string' ? z.naechster_schritt : (z.naechster_schritt as { code: string }).code)

  async function laden() {
    try {
      const r = await query('eingang.liste', { filter: { zustand: ['rueckfrage', 'vorgeschlagen', 'gelesen', 'neu'] }, sortierung: '-erstellt_am', pro_seite: 100 })
      zeilen = [...r.zeilen].sort((a, b) => Number(b.rueckfrage_offen) - Number(a.rueckfrage_offen))
      const offen = zeilen.filter((z) => z.rueckfrage_offen)
      fragen = Object.fromEntries(await Promise.all(offen.map(async (z) => [z.vorgang_id, await query('vorgang.lesen', { vorgang_id: z.vorgang_id })])))
    } catch (e) {
      error = e
    }
  }
  laden()

  // Commands of a Regel the Freigaberichtlinie did not let it run alone: a person accepts or declines.
  let bestaetigungen = $state<Schemas['Bestaetigung'][]>([])
  const bestLaden = () => query('bestaetigung.liste', { filter: { zustand: ['offen'] }, pro_seite: 100 }).then((r) => (bestaetigungen = r.zeilen), (e) => (error = e))
  bestLaden()
  async function entscheiden(b: Schemas['Bestaetigung'], ja: boolean) {
    error = null
    try {
      if (ja) await command('bestaetigung.annehmen', { bestaetigung_id: b.bestaetigung_id })
      else await command('bestaetigung.ablehnen', { bestaetigung_id: b.bestaetigung_id })
      toast(t(ja ? 'bestaetigung.angenommen' : 'bestaetigung.abgelehnt'))
    } catch (e) {
      error = e
    }
    zaehlen()
    await Promise.all([bestLaden(), laden()])
  }

  async function antworten(rueckfrageId: string, code: string) {
    error = null
    try {
      const r = await command('rueckfrage.beantworten', { rueckfrage_id: rueckfrageId, antwort: code })
      zaehlen()
      if (r.buchung_id)
        toast(t('toast.gebucht'), async () => {
          await command('buchung.stornieren', { buchung_id: r.buchung_id! }, { begruendung: t('rueckgaengig.begruendung') }).catch((e) => (error = e))
          zaehlen()
          laden()
        })
      else toast(t('toast.beantwortet'))
      await laden()
    } catch (e) {
      error = e
    }
  }
</script>

<h1 class="sr">{t('start.tab.erledigen')}</h1>
<Refusal {error} />
{#if bestaetigungen.length}
  <ul class="rows queue">
    {#each bestaetigungen as b (b.bestaetigung_id)}
      <li class="karte attn" data-testid="bestaetigung">
        <p><strong>{t('bestaetigung.titel', { regel: b.regel_name })}</strong></p>
        <p>{b.satz}</p>
        <p class="quiet"><code>{b.command}</code> · <a href={`#/konto/automatisierung/regeln/${b.regel_id}`}>{t('bestaetigung.zur_regel')}</a></p>
        <div class="actions left">
          <button type="button" class="btn primary" onclick={() => entscheiden(b, true)}>{t('bestaetigung.annehmen')}</button>
          <button type="button" class="btn" onclick={() => entscheiden(b, false)}>{t('bestaetigung.ablehnen')}</button>
        </div>
      </li>
    {/each}
  </ul>
{/if}
{#if zeilen && !zeilen.length && !bestaetigungen.length}
  <Empty title={t('erledigen.leer.titel')} text={t('erledigen.leer.text')}><a class="btn" href="#/startseite/scannen">{t('eingang.hochladen')}</a></Empty>
{:else if zeilen}
  <ul class="rows queue">
    {#each zeilen as z (z.vorgang_id)}
      {@const frage = fragen[z.vorgang_id]?.rueckfragen.find((r) => r.zustand === 'offen')}
      <li class="karte" class:attn={!!frage}>
        <div class="rest">
          <a href={href(`/startseite/erledigen/${z.vorgang_id}`)}><strong>{z.zeile}</strong></a>
          <span class="betrag">{geld(z.betrag)}</span>
        </div>
        {#if frage}
          <p>{frage.frage}</p>
          <div class="actions left">
            {#each frage.antworten as a (a.code)}<button type="button" class="btn" onclick={() => antworten(frage.rueckfrage_id, a.code)}>{a.text}</button>{/each}
          </div>
        {:else}
          <p class="actions left"><a class="btn" href={href(`/startseite/erledigen/${z.vorgang_id}`)}>{t(`schritt.${schritt(z)}` as Key)}<span class="sr"> {z.zeile}</span></a></p>
        {/if}
      </li>
    {/each}
  </ul>
{/if}
