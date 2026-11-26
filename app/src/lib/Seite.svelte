<script lang="ts">
  // A Rechnung as its page reads: the one template (logo or company name, sender, recipient,
  // number, dates, positions, net, tax per rate, total, payment terms, the required notes and the
  // free text). It shows the facts of the instance; the stored PDF is the document itself.
  import { t, datum } from './i18n.svelte'
  import { cent, geld } from './buch'
  import { markdown, fett, type Rechnung } from './einnahmen.svelte'

  let { r, logo }: { r: Rechnung; logo?: string | null } = $props()
  const a = $derived(r.sender)
  const k = $derived(r.customer)
  const zeile = $derived([a.name, a.street, [a.postal_code, a.city].filter(Boolean).join(' ')].filter(Boolean).join(' · '))
  const blocks = $derived(markdown(r.text))
  const titel = $derived(t(r.kind === 'storno' ? 'seite.storno' : r.kind === 'korrektur' ? 'seite.korrektur' : r.kind === 'berichtigung' ? 'seite.berichtigung' : r.kind === 'anzahlung' ? 'seite.anzahlung' : r.kind === 'schluss' ? 'seite.schluss' : 'seite.rechnung'))
  // An Anzahlungsrechnung names the expected time of the service, not a service done.
  const leistung = $derived(t(r.kind === 'anzahlung' ? 'seite.leistung.voraussichtlich' : 'seite.leistung'))
</script>

{#snippet inline(z: string)}{#each fett(z) as s, i (i)}{#if s.fett}<strong>{s.text}</strong>{:else}{s.text}{/if}{/each}{/snippet}

<figure class="a4" aria-label={t('seite.label', { nr: r.number ?? t('re.ohne_nummer') })} data-testid="seite">
  <div class="blatt">
    <div class="a4-kopf">
      {#if logo}<img src={logo} alt={t('ra.logo.alt')} />{:else}<strong class="a4-name">{a.name}</strong>{/if}
      <span class="a4-abs">{a.name}<br />{a.street ?? ''}<br />{[a.postal_code, a.city].filter(Boolean).join(' ')}</span>
    </div>
    <p class="a4-zeile">{zeile}</p>
    <div class="a4-an">
      <p>{k.name}<br />{k.street ?? ''}<br />{[k.postal_code, k.city].filter(Boolean).join(' ')}{#if k.land !== 'DE'}<br />{k.land}{/if}</p>
      <dl>
        <div><dt>{t('seite.nummer')}</dt><dd>{#if r.number}{r.number}{:else}<span class="entwurf">{t('seite.entwurf')}</span>{/if}</dd></div>
        <div><dt>{t('seite.datum')}</dt><dd>{datum(r.rechnungsdatum) || '–'}</dd></div>
        {#if r.leistungsdatum}<div><dt>{leistung}</dt><dd>{datum(r.leistungsdatum)}</dd></div>{/if}
        {#if r.leistungszeitraum}<div><dt>{leistung}</dt><dd>{datum(r.leistungszeitraum.von)} – {datum(r.leistungszeitraum.bis)}</dd></div>{/if}
        {#if k.ust_idnr}<div><dt>{t('seite.ustid_kunde')}</dt><dd>{k.ust_idnr}</dd></div>{/if}
      </dl>
    </div>
    <p class="a4-titel">{titel} {r.number ?? ''}</p>
    {#if r.kind === 'anzahlung'}<p>{t(r.service_time_not_agreed ? 'seite.leistung.offen' : 'seite.anzahlung.satz')}</p>{/if}
    {#if r.kind === 'anzahlung' && r.received_on}<p data-testid="erhalten">{t('seite.anzahlung.erhalten', { datum: datum(r.received_on) })}</p>{/if}
    {#if r.bezug}<p class="a4-bezug" data-testid="bezug">{t(r.kind === 'storno' ? 'seite.bezug.storno' : r.kind === 'berichtigung' ? 'seite.bezug.berichtigung' : 'seite.bezug.korrektur', { nr: r.bezug.number, datum: datum(r.bezug.rechnungsdatum) })}</p>{/if}
    <table>
      <tbody>
        {#each r.positionen as p (p.pos)}<tr><td>{p.menge} {p.einheit} × {p.name}</td><td>{geld(p.netto)}</td></tr>{/each}
        <tr class="sub"><td>{t('seite.netto')}</td><td>{geld(r.totals.netto)}</td></tr>
        {#each r.totals.steuer as s (s.satz)}{#if Number(s.satz) > 0}<tr><td>{t('seite.ust', { satz: String(s.satz) })}</td><td>{geld(s.steuer)}</td></tr>{/if}{/each}
        <tr class="tot"><td>{t('seite.summe')}</td><td>{geld(r.totals.brutto)}</td></tr>
        {#each r.deductions as a (a.number)}
          <tr><td>{t('seite.abzug', { nr: a.number })}<br /><small>{t('seite.abzug.detail', { datum: datum(a.received_until), netto: geld(a.net), steuer: geld(a.tax) })}</small></td><td>{geld(-((cent(String(a.net)) ?? 0) + (cent(String(a.tax)) ?? 0)))}</td></tr>
        {/each}
        {#if r.deductions.length}<tr class="tot"><td>{t('seite.amount_due')}</td><td data-testid="amount_due">{geld(r.amount_due)}</td></tr>{/if}
      </tbody>
    </table>
    {#if r.due_on}<p>{t('seite.zahlbar', { datum: datum(r.due_on) })}</p>{/if}
    {#each r.notices.filter((h) => h.code !== 'e_rechnung_zustimmung') as h (h.code)}<p>{h.text}</p>{/each}
    {#if blocks.length}
      <div class="a4-text">
        {#each blocks as b, i (i)}
          {#if b.art === 'h'}<h4>{@render inline(b.zeilen[0])}</h4>
          {:else if b.art === 'ul'}<ul>{#each b.zeilen as z, j (j)}<li>{@render inline(z)}</li>{/each}</ul>
          {:else}<p>{#each b.zeilen as z, j (j)}{#if j}<br />{/if}{@render inline(z)}{/each}</p>{/if}
        {/each}
      </div>
    {/if}
    <p class="a4-fuss">{[a.name, a.steuernummer ? `${t('seite.stnr')} ${a.steuernummer}` : '', a.ust_idnr ? `${t('seite.ustid')} ${a.ust_idnr}` : '', a.iban ? `IBAN ${a.iban}` : ''].filter(Boolean).join(' · ')}</p>
  </div>
</figure>
