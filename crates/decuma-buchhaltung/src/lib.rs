//! Books 1: the Eingang (Einlieferung, Beleg with pages, Belegdaten, Vorgang, Rückfrage), the
//! capture of a Beleg into a Buchung, and the insert-only, balanced Journal per Betrieb with its
//! Kontenplan, Steuerschlüssel and Kategorien from the Regelwerk (issue #113, ADR 0024).

use decuma_commands::{Actor, Code, Ctx, Entry, Error, entry};
use decuma_core::Uuid;
use sha2::{Digest, Sha256};

pub mod abgleich;
pub mod anlage;
pub mod anzahlung;
pub mod ausfall;
pub mod ausgaben;
pub mod auto_booking;
pub mod automatik;
pub mod bank;
pub mod bank_connection;
pub mod bank_dedup;
pub mod bank_port;
pub mod bank_schedule;
pub mod bankformat;
pub mod batch;
pub mod category_offer;
pub mod datev;
pub mod eingang;
pub mod erechnung;
pub mod erechnung_lesen;
pub mod erfassung;
pub mod fixkosten;
pub mod gesellschafter;
pub mod gutschrift;
pub mod journal;
pub mod kasse;
pub mod kategorie_vorschlag;
pub mod kleinunternehmer;
pub mod kostenstelle;
pub mod ku_advance;
pub mod mahnung;
pub mod nicht_faellig;
pub mod partner;
pub mod pdf;
pub mod reading;
pub mod rechnung;
pub mod rechnungsbesitz;
pub mod rechnungspruefung;
pub mod refund;
pub mod regeln;
pub mod serie;
pub mod skonto;
pub mod sperre;
pub mod supply_date;
pub mod waehrung;
pub mod wertabgabe;
pub mod zahlung;
pub mod zahlungsdienstleister;

pub use eingang::Grenzen;

pub fn commands() -> Vec<Entry> {
    vec![
        entry::<regeln::SteuerschluesselGueltig>(),
        entry::<regeln::KategorieListe>(),
        entry::<journal::Buchen>(),
        entry::<journal::Stornieren>(),
        entry::<journal::Korrigieren>(),
        entry::<journal::Lesen>(),
        entry::<journal::JournalListe>(),
        entry::<journal::KontenplanLesen>(),
        entry::<journal::KontoBlatt>(),
        entry::<journal::KontoAnlegen>(),
        entry::<eingang::DateiAblegen>(),
        entry::<eingang::QualityLimits>(),
        entry::<eingang::Einliefern>(),
        entry::<eingang::BelegReadAgain>(),
        entry::<eingang::Einstellungen>(),
        entry::<eingang::EinstellungenSetzen>(),
        entry::<eingang::EingangListe>(),
        entry::<eingang::Zaehler>(),
        entry::<eingang::VorgangLesen>(),
        entry::<eingang::BelegLesen>(),
        entry::<eingang::BelegeListe>(),
        entry::<eingang::OhneBuchungErledigen>(),
        entry::<eingang::Zuordnen>(),
        entry::<eingang::Zusammenfuehren>(),
        entry::<eingang::RueckfrageBeantworten>(),
        entry::<reading::IssuerAnswerList>(),
        entry::<reading::IssuerAnswerRevoke>(),
        entry::<batch::Groups>(),
        entry::<batch::PrecedentsQuery>(),
        entry::<eingang::RueckfrageZurueckziehen>(),
        entry::<eingang::SettleBooked>(),
        entry::<eingang::CountBookedOpen>(),
        entry::<kategorie_vorschlag::KategorieVorschlagen>(),
        entry::<kategorie_vorschlag::BankumsatzKategorieVorschlagen>(),
        entry::<auto_booking::BookAutomatically>(),
        entry::<auto_booking::Get>(),
        entry::<auto_booking::Set>(),
        entry::<erfassung::Erfassen>(),
        entry::<erfassung::BelegdatenKorrigieren>(),
        entry::<waehrung::KursErfassen>(),
        entry::<waehrung::KursListe>(),
        entry::<waehrung::CurrencyAddCommand>(),
        entry::<waehrung::ReferenceRateRecord>(),
        entry::<waehrung::ReferenceRateList>(),
        entry::<ausfall::ForderungAusbuchen>(),
        entry::<kasse::KasseAnlegen>(),
        entry::<kasse::KasseListe>(),
        entry::<kasse::Eintragen>(),
        entry::<gesellschafter::GesellschafterAnlegen>(),
        entry::<gesellschafter::GesellschafterListe>(),
        entry::<ausfall::RestErlassen>(),
        entry::<ausfall::VerbindlichkeitAusbuchen>(),
        entry::<kasse::Stornieren>(),
        entry::<kasse::KassensturzErfassen>(),
        entry::<kasse::Lesen>(),
        entry::<rechnungspruefung::Lesen>(),
        entry::<rechnungspruefung::EingangsrechnungListe>(),
        entry::<rechnungspruefung::BerichtigungEingegangen>(),
        entry::<rechnungsbesitz::Offen>(),
        entry::<rechnungsbesitz::Bestaetigen>(),
        entry::<wertabgabe::WertabgabeListe>(),
        entry::<wertabgabe::WertabgabeBuchen>(),
        entry::<bank::BankkontoAnlegen>(),
        entry::<bank::BankkontoAendern>(),
        entry::<bank::BankkontoSchliessen>(),
        entry::<bank::BankkontoListe>(),
        entry::<bank::BankprofilListe>(),
        entry::<bank::BankprofilAnlegen>(),
        entry::<bank::BankprofilAendern>(),
        entry::<bank::BankprofilEntfernen>(),
        entry::<bank::BankdateiErkennen>(),
        entry::<bank::BankdateiImportieren>(),
        entry::<bank::BankumsaetzeEinliefern>(),
        entry::<bank_port::BankTransactionFetch>(),
        entry::<bank_port::BankConnectionAccounts>(),
        entry::<bank_connection::BankConnectionStart>(),
        entry::<bank_connection::BankConnectionComplete>(),
        entry::<bank_connection::BankConnectionSync>(),
        entry::<bank_connection::BankConnectionRevoke>(),
        entry::<bank_connection::BankConnectionList>(),
        entry::<bank_connection::BankConnectionBanks>(),
        entry::<bank_connection::BankConnectionPreparation>(),
        entry::<bank::BankimportSaldoPruefen>(),
        entry::<bank::BankumsaetzeVorgelegtEntscheiden>(),
        entry::<bank_dedup::BankTransactionListDuplicates>(),
        entry::<bank_dedup::BankTransactionMarkDuplicates>(),
        entry::<bank_dedup::BankTransactionUnmarkDuplicate>(),
        entry::<bank_dedup::BankTransactionRetireDuplicate>(),
        entry::<bank::BankumsaetzeBuchungstagFestlegen>(),
        entry::<bank::BankimportAnfangsdatumFestlegen>(),
        entry::<abgleich::BankumsatzListe>(),
        entry::<abgleich::BankumsatzLesen>(),
        entry::<abgleich::Zuordnen>(),
        entry::<abgleich::PassendeZuordnen>(),
        entry::<abgleich::Loesen>(),
        entry::<abgleich::Klaeren>(),
        entry::<zahlungsdienstleister::Create>(),
        entry::<zahlungsdienstleister::SetContract>(),
        entry::<zahlungsdienstleister::SetFacts>(),
        entry::<zahlungsdienstleister::SetNotPaidUntil>(),
        entry::<ku_advance::SetAdvancePeriod>(),
        entry::<zahlungsdienstleister::ConfirmPayments>(),
        entry::<zahlungsdienstleister::List>(),
        entry::<zahlungsdienstleister::MarkPayout>(),
        entry::<zahlungsdienstleister::UnmarkPayout>(),
        entry::<zahlung::ZahlungErfassen>(),
        entry::<zahlung::OffenePostenListe>(),
        entry::<zahlung::OffenerPostenLesen>(),
        entry::<nicht_faellig::Umbuchen>(),
        entry::<kleinunternehmer::Status>(),
        entry::<kostenstelle::Anlegen>(),
        entry::<kostenstelle::Archivieren>(),
        entry::<kostenstelle::Loeschen>(),
        entry::<kostenstelle::ListeAbfrage>(),
        entry::<kostenstelle::KontenrahmenWaehlen>(),
        entry::<partner::Anlegen>(),
        entry::<partner::Aendern>(),
        entry::<partner::Archivieren>(),
        entry::<partner::BankdatenSetzen>(),
        entry::<partner::Lesen>(),
        entry::<partner::ListeAbfrage>(),
        entry::<partner::Importieren>(),
        entry::<partner::UstIdPruefen>(),
        entry::<partner::ProduktAnlegen>(),
        entry::<partner::ProduktAendern>(),
        entry::<partner::ProduktArchivieren>(),
        entry::<partner::ProduktListe>(),
        entry::<rechnung::EntwurfAnlegen>(),
        entry::<rechnung::EntwurfAendern>(),
        entry::<rechnung::EntwurfLoeschen>(),
        entry::<rechnung::Vorschau>(),
        entry::<rechnung::Ausstellen>(),
        entry::<rechnung::Stornieren>(),
        entry::<rechnung::Korrigieren>(),
        entry::<rechnung::ZustimmungErfassen>(),
        entry::<gutschrift::ObjectionRecord>(),
        entry::<rechnung::Einliefern>(),
        entry::<rechnung::Lesen>(),
        entry::<rechnung::ListeAbfrage>(),
        entry::<rechnung::Ausgeben>(),
        entry::<rechnung::XmlKopie>(),
        entry::<rechnung::AlsERechnungBerichtigen>(),
        entry::<rechnung::AngabenLesen>(),
        entry::<rechnung::AngabenSetzenCmd>(),
        entry::<rechnung::BankUndSteuerSetzenCmd>(),
        entry::<rechnung::Senden>(),
        entry::<rechnung::AlsGesendetMarkieren>(),
        entry::<serie::AngebotAnlegen>(),
        entry::<serie::AngebotAendern>(),
        entry::<serie::AngebotStatus>(),
        entry::<serie::InRechnungUmwandeln>(),
        entry::<serie::AngebotLesen>(),
        entry::<serie::AngebotListe>(),
        entry::<serie::SerieAnlegen>(),
        entry::<serie::SerieAendern>(),
        entry::<serie::SeriePausieren>(),
        entry::<serie::SerieFortsetzen>(),
        entry::<serie::SerieLesen>(),
        entry::<serie::SerieListe>(),
        entry::<serie::SerieAusfuehren>(),
        entry::<serie::EinnahmenFaellig>(),
        entry::<fixkosten::Anlegen>(),
        entry::<fixkosten::Aendern>(),
        entry::<fixkosten::Beenden>(),
        entry::<fixkosten::Lesen>(),
        entry::<fixkosten::ListeAbfrage>(),
        entry::<fixkosten::Ausfuehren>(),
        entry::<fixkosten::BelegZuordnen>(),
        entry::<fixkosten::BezugBestaetigen>(),
        entry::<fixkosten::AngabenErgaenzen>(),
        entry::<fixkosten::AbweichungKlaeren>(),
        entry::<mahnung::EinstellungenLesen>(),
        entry::<mahnung::Einstellen>(),
        entry::<mahnung::Ausschalten>(),
        entry::<mahnung::ListeAbfrage>(),
        entry::<mahnung::FallLesen>(),
        entry::<mahnung::Erstellen>(),
        entry::<mahnung::Senden>(),
        entry::<mahnung::AlsGesendetMarkieren>(),
        entry::<mahnung::Verwerfen>(),
        entry::<mahnung::Aussetzen>(),
        entry::<mahnung::Fortsetzen>(),
    ]
}

pub(crate) use decuma_commands::internal;

pub(crate) fn sha256(b: &[u8]) -> Vec<u8> {
    Sha256::digest(b).to_vec()
}

pub(crate) fn json<T: serde::Serialize>(v: &T) -> Result<serde_json::Value, Error> {
    serde_json::to_value(v).map_err(internal)
}

pub(crate) fn actor_json(ctx: &Ctx) -> Result<serde_json::Value, Error> {
    json(&ctx.actor)
}

/// The Actor in one line, for the author of an Eigenbeleg.
pub(crate) fn actor_text(a: &Actor) -> String {
    match a {
        Actor::Human { account_id } => format!("Person (Account {account_id})"),
        Actor::ApiSchluessel { id } => format!("API-Schlüssel {id}"),
        Actor::Regel { id } => format!("Regel {id}"),
        Actor::Agent { id, .. } => format!("Agent {id}"),
        Actor::Anonymous => "anonym".into(),
        Actor::System { name } => format!("System ({name})"),
    }
}

pub(crate) fn not_found(was: &str, de: &str) -> Error {
    Error::new(Code::NotFound, format!("no such {was}"))
        .de(format!("{de} gibt es nicht."))
        .next(format!("Check the id; list what exists first ({was} lists)."))
        .next_de("Prüfe die Id; lies zuerst die Liste.")
}

/// The one German formatter of amounts, days and months in every German text (`DE.eur`, `DE.tag`,
/// `DE.monat`); a Betrag or NaiveDate never goes into a German text by `{}`.
pub(crate) const DE: decuma_commands::Sprache = decuma_commands::Sprache::De;

pub(crate) use decuma_commands::validation;

/// The Betrieb a Journal Command acts on: the given one, else the main Betrieb (`haupt`, the first one
/// created; R-F-09). A natürliche Person keeps one Journal, Kontenplan and Gewinnermittlung per
/// Betrieb (kb legal/unternehmer-mehrere-betriebe.md, "Folgen für die Software"); the Umsatzsteuer
/// is the Unternehmer's over all his Betriebe and never asks for one. A Mandant without a Betrieb
/// ("Privat") has no Journal; every Journal Command refuses it with `not_allowed`.
pub async fn betrieb(ctx: &mut Ctx, id: Option<Uuid>) -> Result<Uuid, Error> {
    const KEY: &str = "decuma_buchhaltung::betrieb";
    let ids: Vec<Uuid> = match ctx.memo::<Vec<Uuid>>(KEY) {
        Some(ids) => (*ids).clone(),
        None => {
            let ids: Vec<Uuid> = sqlx::query_scalar("select id from betrieb order by haupt desc, angelegt_am, id")
                .fetch_all(ctx.db())
                .await?;
            ctx.memo_put(KEY.into(), ids.clone());
            ids
        }
    };
    match (id, ids.as_slice()) {
        (_, []) => Err(Error::new(
            Code::NotAllowed,
            "this Mandant has no Betrieb and therefore no Journal; nothing is booked here",
        )
        .de("Hier gibt es keinen Betrieb und damit kein Journal; hier wird nichts gebucht.")
        .next("Collect and download Belege (beleg.deliver, beleg.list); book in a Mandant with a Betrieb.")
        .next_de("Lege Belege ab und lade sie herunter; gebucht wird, sobald ein Betrieb angelegt ist.")),
        (Some(i), all) if all.contains(&i) => Ok(i),
        (Some(_), _) => Err(not_found("Betrieb", "Diesen Betrieb")),
        (None, [main, ..]) => Ok(*main),
    }
}

/// The day the activity began as stated (Stammdatum of the Betrieb; the earliest Betrieb for the
/// Unternehmer of the Umsatzsteuer).
pub async fn taetigkeit_beginn(ctx: &mut Ctx) -> Result<Option<chrono::NaiveDate>, Error> {
    Ok(sqlx::query_scalar("select min(taetigkeit_beginn) from betrieb")
        .fetch_one(ctx.db())
        .await?)
}

/// The day the activity counts from: the stated Beginn, without one 1 January of the year of the
/// first Buchung (domain review 2026-11-24). Used by the founders' rule of
/// the Voranmeldungszeitraum, which only raises a Rückfrage; never for a rule that decides whether
/// an amount is taxable (the Kleinunternehmer year of foundation reads the stated Beginn).
pub async fn taetigkeit_ab(ctx: &mut Ctx) -> Result<Option<chrono::NaiveDate>, Error> {
    if let Some(b) = taetigkeit_beginn(ctx).await? {
        return Ok(Some(b));
    }
    let erste: Option<chrono::NaiveDate> = sqlx::query_scalar("select min(datum) from buchung")
        .fetch_one(ctx.db())
        .await?;
    Ok(erste.and_then(|d| chrono::NaiveDate::from_ymd_opt(chrono::Datelike::year(&d), 1, 1)))
}

/// Whether the Mandant has a Betrieb at all.
pub(crate) async fn hat_betrieb(ctx: &mut Ctx) -> Result<bool, Error> {
    Ok(sqlx::query_scalar("select exists(select 1 from betrieb)")
        .fetch_one(ctx.db())
        .await?)
}
