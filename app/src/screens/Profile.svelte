<script lang="ts">
  // Konto > Automatisierung > Schnittstellen > Bankkonto, Zuordnungsprofile (D-426 (11)): the saved
  // mappings of CSV bank files (an import saves the one it recognised), each removable; which
  // column holds which field, date and number format, sign convention, lines to skip and the text
  // encoding. The synthetic example profile ships with the build and is copied, never changed.
  import { command, query } from '../lib/api'
  import { t } from '../lib/i18n.svelte'
  import { toast } from '../lib/toast.svelte'
  import { tip } from '../lib/tip'
  import type { Bankprofil, Profil } from '../lib/bank'
  import type { Key } from '../lib/strings'
  import Refusal from '../lib/Refusal.svelte'

  let profile = $state<Bankprofil[]>([])
  let error = $state<unknown>(null)
  const laden = () => query('bank_profile.list', {}).then((p) => (profile = p), (e) => (error = e))
  laden()

  const SPALTEN = ['buchungstag', 'valuta', 'betrag', 'saldo', 'name', 'iban', 'verwendungszweck', 'bankreferenz'] as const
  const PFLICHT = ['buchungstag', 'betrag']
  /** The API name of a column field. */
  const API: Record<string, string> = { betrag: 'amount', buchungstag: 'posting_date', valuta: 'value_date', verwendungszweck: 'remittance_info', bankreferenz: 'bank_reference' }
  const api = (k: string) => API[k] ?? k
  // The order of DATUMSFORMATE in crates/decuma-buchhaltung/src/bankformat.rs; the type is generated from it.
  const DATUMSFORMATE: Profil['datumsformat'][] = ['TT.MM.JJJJ', 'JJJJ-MM-TT', 'TT.MM.JJ', 'TT-MM-JJJJ', 'TT-MM-JJ', 'TT/MM/JJJJ', 'TT/MM/JJ', 'JJJJ/MM/TT', 'JJJJ.MM.TT', 'MM/TT/JJJJ']
  /** The profile being edited: `id` empty for a new one (a copy). */
  let form = $state<{ id: string; name: string; p: Profil; kopf: string; ohne: boolean; spalten: Record<string, string>; vz: { art: string; spalte: string; soll: string; haben: string } } | null>(null)
  const ohneKopf = (p: Profil) => !p.ueberschriften && !p.ohne_ueberschriften
  let busy = $state(false)

  async function entfernen(b: Bankprofil) {
    error = null
    try {
      await command('bank_profile.delete', { profile_id: b.profile_id })
      toast(t('profil.entfernt'))
      await laden()
    } catch (err) {
      error = err
    }
  }

  function bearbeiten(b: Bankprofil, kopie: boolean) {
    const p = $state.snapshot(b.profile) as Profil
    form = {
      id: kopie ? '' : b.profile_id,
      name: kopie ? t('profil.kopie', { name: b.name }) : b.name,
      p,
      kopf: (p.ueberschriften ?? []).join(p.trennzeichen),
      ohne: !!p.ohne_ueberschriften,
      spalten: Object.fromEntries(SPALTEN.map((k) => [k, p.columns[api(k) as keyof Profil['columns']] == null ? '' : String(p.columns[api(k) as keyof Profil['columns']])])),
      vz: p.vorzeichen.kind === 'kennzeichen' ? { art: 'kennzeichen', spalte: String(p.vorzeichen.column), soll: p.vorzeichen.soll, haben: p.vorzeichen.haben } : { art: 'im_betrag', spalte: '', soll: 'S', haben: 'H' },
    }
  }

  async function speichern(e: SubmitEvent) {
    e.preventDefault()
    if (!form) return
    busy = true
    error = null
    const zahl = (v: unknown) => (v === '' || v == null ? null : Number(v))
    const profil: Profil = {
      ...form.p,
      kopfzeilen: Number(form.p.kopfzeilen),
      fusszeilen: Number(form.p.fusszeilen ?? 0),
      tausendertrenner: form.p.tausendertrenner || null,
      currency: form.p.currency?.trim().toUpperCase() || null,
      ueberschriften: form.ohne ? null : form.kopf.split(form.p.trennzeichen).map((x) => x.trim()),
      ohne_ueberschriften: form.ohne || undefined,
      columns: Object.fromEntries(SPALTEN.map((k) => [api(k), zahl(form!.spalten[k])])) as Profil['columns'],
      vorzeichen: form.vz.art === 'kennzeichen' ? { kind: 'kennzeichen', column: Number(form.vz.spalte), soll: form.vz.soll, haben: form.vz.haben } : { kind: 'im_betrag' },
    }
    try {
      if (form.id) await command('bank_profile.update', { profile_id: form.id, name: form.name.trim(), profile: profil })
      else await command('bank_profile.create', { name: form.name.trim(), profile: profil })
      toast(t('toast.gespeichert'))
      form = null
      await laden()
    } catch (err) {
      error = err
    } finally {
      busy = false
    }
  }
</script>

<section class="profile" aria-labelledby="profile-h">
  <h3 id="profile-h" use:tip={t('profil.tip')}>{t('profil.titel')}</h3>
  <p class="quiet small">{t('profil.lead')}</p>
  <ul class="rows">
    {#each profile as b (b.profile_id)}
      <li class="profil">
        <span><strong>{b.name}</strong><br /><span class="quiet small">{b.example ? t('profil.beispiel') : t('profil.eigen')} · {t('profil.felder', { n: Object.values(b.profile.columns).filter((x) => x != null).length })}</span>{#if ohneKopf(b.profile)}<br /><span class="mark attn" data-testid="ohne-ueberschriften">{t('profil.ueberschriften_fehlen')}</span>{/if}</span>
        <span class="actions">
          {#if !b.example}<button type="button" class="link-btn" onclick={() => bearbeiten(b, false)}>{t('profil.aendern')}<span class="sr"> {b.name}</span></button>
            <button type="button" class="link-btn" onclick={() => entfernen(b)}>{t('profil.entfernen')}<span class="sr"> {b.name}</span></button>{/if}
          <button type="button" class="link-btn" onclick={() => bearbeiten(b, true)}>{t('profil.kopieren')}<span class="sr"> {b.name}</span></button>
        </span>
      </li>
    {/each}
  </ul>

  {#if form}
    <form onsubmit={speichern} aria-label={t('profil.bearbeiten')}>
      <label class="field"><span>{t('profil.name')}</span><input bind:value={form.name} required autocomplete="off" /></label>
      <div class="satz zwei">
        <label class="field"><span>{t('profil.trennzeichen')}</span><input bind:value={form.p.trennzeichen} required maxlength="1" /></label>
        <label class="field"><span>{t('profil.kodierung')}</span><select bind:value={form.p.encoding}><option value="utf-8">UTF-8</option><option value="iso-8859-1">ISO-8859-1</option><option value="windows-1252">Windows-1252</option></select></label>
        <label class="field"><span>{t('profil.kopfzeilen')}</span><input type="number" min="0" bind:value={form.p.kopfzeilen} required /></label>
        <label class="field"><span>{t('profil.fusszeilen')}</span><input type="number" min="0" bind:value={form.p.fusszeilen} /></label>
        <label class="field"><span>{t('profil.datumsformat')}</span><select bind:value={form.p.datumsformat}>{#each DATUMSFORMATE as f}<option>{f}</option>{/each}</select></label>
        <label class="field"><span>{t('profil.dezimaltrenner')}</span><select bind:value={form.p.dezimaltrenner}><option>,</option><option>.</option></select></label>
        <label class="field"><span>{t('profil.tausendertrenner')}</span><input bind:value={form.p.tausendertrenner} maxlength="1" /></label>
        <label class="field"><span use:tip={t('b7.profil.currency.tip')}>{t('b7.profil.currency')}</span><input bind:value={form.p.currency} maxlength="3" autocomplete="off" placeholder="EUR" /></label>
      </div>
      <label class="check"><input type="checkbox" bind:checked={form.ohne} /><span>{t('profil.ohne_ueberschriften')}</span></label>
      {#if !form.ohne}<label class="field"><span use:tip={t('profil.ueberschriften.tip')}>{t('profil.ueberschriften')}</span><input bind:value={form.kopf} required autocomplete="off" placeholder={['Buchungstag', 'Verwendungszweck', 'Betrag'].join(form.p.trennzeichen)} /></label>{/if}
      <fieldset>
        <legend use:tip={t('profil.spalten.tip')}>{t('profil.spalten')}</legend>
        <div class="satz zwei">
          {#each SPALTEN as k (k)}
            <label class="field"><span>{t(`profil.spalte.${k}` as Key)}</span><input type="number" min="1" bind:value={form.spalten[k]} required={PFLICHT.includes(k)} /></label>
          {/each}
        </div>
      </fieldset>
      <fieldset>
        <legend>{t('profil.vorzeichen')}</legend>
        <select aria-label={t('profil.vorzeichen')} bind:value={form.vz.art}><option value="im_betrag">{t('profil.vorzeichen.im_betrag')}</option><option value="kennzeichen">{t('profil.vorzeichen.kennzeichen')}</option></select>
        {#if form.vz.art === 'kennzeichen'}
          <div class="satz zwei">
            <label class="field"><span>{t('profil.vorzeichen.spalte')}</span><input type="number" min="1" bind:value={form.vz.spalte} required /></label>
            <label class="field"><span>{t('profil.vorzeichen.soll')}</span><input bind:value={form.vz.soll} required /></label>
            <label class="field"><span>{t('profil.vorzeichen.haben')}</span><input bind:value={form.vz.haben} required /></label>
          </div>
        {/if}
      </fieldset>
      <div class="actions left">
        <button type="button" class="btn" onclick={() => (form = null)}>{t('aktion.abbrechen')}</button>
        <button class="btn primary" disabled={busy}>{t('aktion.speichern')}</button>
      </div>
    </form>
  {/if}
  <Refusal {error} />
</section>

<style>
  .profile {
    margin-top: var(--s5);
  }
  .profil {
    display: flex;
    justify-content: space-between;
    align-items: center;
    gap: var(--s3);
    padding: var(--s2) 0;
    border-bottom: var(--hairline);
  }
  .profil .actions {
    display: flex;
    flex-wrap: wrap;
    justify-content: flex-end;
    gap: var(--s3);
  }
</style>
