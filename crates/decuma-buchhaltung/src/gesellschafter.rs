//! Gesellschafter of a Personengesellschaft (Books 4 block 3, verdict 11; kb
//! jahresabschluss/gliederung-bilanz-und-guv.md, "Privat ausgelegt, Einlage und Entnahme bei der
//! Personengesellschaft"): each persönlich haftender Gesellschafter gets an Entnahme and an Einlage
//! Konto of the Vollhafter blocks (SKR04 2100 / 2180, SKR03 1800 / 1890, then the numbers 2 to 8 of
//! the block). Every private booking of a Personengesellschaft names the Gesellschafter. A
//! Kommanditist and an outlay to be reimbursed are refused: both need a decision on the
//! Gesellschaftsvertrag that is not stored.

use decuma_commands::{Command, Ctx, Error, Freigabeklasse, Kind};
use decuma_core::{Rechtsform, Uuid};
use serde::{Deserialize, Serialize};

use crate::{betrieb, journal, not_found, validation};

/// persönlich haftend (GbR, OHG, PartG, Komplementär) or Kommanditist.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Haftung {
    Vollhafter,
    Kommanditist,
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GesellschafterNeu {
    pub name: String,
    pub haftung: Haftung,
}

#[derive(Serialize, schemars::JsonSchema)]
pub struct Gesellschafter {
    pub gesellschafter_id: Uuid,
    pub name: String,
    pub entnahme_konto: String,
    pub einlage_konto: String,
}

/// The numbers of the block per Gesellschafter: (Entnahme, Einlage), in this order.
fn bloecke(skr04: bool) -> Vec<(String, String)> {
    let (e, i) = if skr04 { (2100, 2180) } else { (1800, 1890) };
    [0, 2, 3, 4, 5, 6, 7, 8]
        .iter()
        .map(|n| ((e + n).to_string(), (i + n).to_string()))
        .collect()
}

async fn mandantenart(ctx: &mut Ctx) -> Result<String, Error> {
    Ok(sqlx::query_scalar("select mandantenart from mandant")
        .fetch_one(ctx.db())
        .await?)
}

/// `gesellschafter.anlegen`.
pub struct GesellschafterAnlegen;

impl Command for GesellschafterAnlegen {
    const NAME: &'static str = "gesellschafter.anlegen";
    const DESCRIPTION: &'static str = "Add a persönlich haftender Gesellschafter of a Personengesellschaft with own Entnahme and Einlage Konten; private bookings name the Gesellschafter.";
    const FREIGABEKLASSE: Option<Freigabeklasse> = Some(Freigabeklasse::LedgerWrite);
    type Payload = GesellschafterNeu;
    type Output = Gesellschafter;
    async fn handle(p: GesellschafterNeu, ctx: &mut Ctx) -> Result<Gesellschafter, Error> {
        let b = betrieb(ctx, None).await?;
        if mandantenart(ctx).await? != "personengesellschaft" {
            return Err(validation(
                "only a Personengesellschaft has Gesellschafter with Privatkonten",
                "Nur eine Personengesellschaft hat Gesellschafter mit Privatkonten.",
            ));
        }
        // GbR, PartG, OHG and the Komplementär of a KG (kb, "Privat ausgelegt, Einlage und Entnahme
        // bei der Personengesellschaft"); the PartG mbB and the GmbH & Co. KG have no rule here.
        if let Some(rf @ (Rechtsform::PartgMbb | Rechtsform::GmbhCoKg)) =
            decuma_mandant::mandant::rechtsform(ctx).await?
        {
            return Err(decuma_mandant::mandant::nicht_fuer(
                rf,
                "Privatkonten per Gesellschafter",
                "Privatkonten je Gesellschafter",
            ));
        }
        if p.haftung == Haftung::Kommanditist {
            return Err(validation(
                "whether the Privatkonten of a Kommanditist are equity or debt follows from the Gesellschaftsvertrag; this product does not book them",
                "Ob die Privatkonten eines Kommanditisten Eigen- oder Fremdkapital sind, folgt aus dem Gesellschaftsvertrag; dieses Produkt bucht sie nicht.",
            )
            .next("That depends on your case. Decuma does not decide it. Book the Kommanditist's movements by hand (buchung.buchen).")
            .next_de("Das hängt von deinem Fall ab. Decuma entscheidet das nicht. Buche die Vorgänge des Kommanditisten von Hand."));
        }
        let name = p.name.trim().to_string();
        if name.is_empty() {
            return Err(validation(
                "give the Gesellschafter a name",
                "Gib den Namen des Gesellschafters an.",
            ));
        }
        let heute = ctx.heute();
        let plan = journal::plan(ctx, b, heute, true).await?;
        let vergeben: Vec<String> =
            sqlx::query_scalar("select entnahme_konto from gesellschafter where betrieb_id = $1")
                .bind(b)
                .fetch_all(ctx.db())
                .await?;
        // ponytail: eight Gesellschafter per block; beyond that the Gesellschafter needs a field of the Buchung (kb).
        let Some((entnahme, einlage)) = bloecke(plan.version.kennung == crate::regeln::KONTENRAHMEN)
            .into_iter()
            .find(|(e, _)| !vergeben.contains(e))
        else {
            return Err(validation(
                "this product books at most eight Gesellschafter",
                "Dieses Produkt bucht höchstens acht Gesellschafter.",
            ));
        };
        for (nr, was) in [(&entnahme, "Entnahmen"), (&einlage, "Einlagen")] {
            if plan.konten.contains_key(nr) {
                continue;
            }
            sqlx::query(
                "insert into konto_eigen (mandant_id, betrieb_id, nummer, art, bezeichnung, angelegt_am) values ($1, $2, $3, 'eigenkapital', $4, $5)",
            )
            .bind(ctx.target.id())
            .bind(b)
            .bind(nr)
            .bind(format!("{was} {name}"))
            .bind(ctx.now)
            .execute(ctx.db())
            .await?;
        }
        let id = Uuid::new_v4();
        sqlx::query(
            "insert into gesellschafter (mandant_id, id, betrieb_id, name, entnahme_konto, einlage_konto, angelegt_am) values ($1, $2, $3, $4, $5, $6, $7)",
        )
        .bind(ctx.target.id())
        .bind(id)
        .bind(b)
        .bind(&name)
        .bind(&entnahme)
        .bind(&einlage)
        .bind(ctx.now)
        .execute(ctx.db())
        .await?;
        Ok(Gesellschafter {
            gesellschafter_id: id,
            name,
            entnahme_konto: entnahme,
            einlage_konto: einlage,
        })
    }
}

#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Leer {}

/// `gesellschafter.liste`.
pub struct GesellschafterListe;

impl Command for GesellschafterListe {
    const NAME: &'static str = "gesellschafter.liste";
    const DESCRIPTION: &'static str =
        "The Gesellschafter of the Personengesellschaft with their Entnahme and Einlage Konten.";
    const KIND: Kind = Kind::Query;
    type Payload = Leer;
    type Output = Vec<Gesellschafter>;
    async fn handle(_: Leer, ctx: &mut Ctx) -> Result<Vec<Gesellschafter>, Error> {
        betrieb(ctx, None).await?;
        let rows: Vec<(Uuid, String, String, String)> = sqlx::query_as(
            "select id, name, entnahme_konto, einlage_konto from gesellschafter order by angelegt_am, name",
        )
        .fetch_all(ctx.db())
        .await?;
        Ok(rows
            .into_iter()
            .map(
                |(gesellschafter_id, name, entnahme_konto, einlage_konto)| Gesellschafter {
                    gesellschafter_id,
                    name,
                    entnahme_konto,
                    einlage_konto,
                },
            )
            .collect())
    }
}

/// The Privatkonto of a private movement: None when the Mandant is no Personengesellschaft (the
/// caller keeps its Konto); for a Personengesellschaft the Gesellschafter is required.
pub(crate) async fn privatkonto(
    ctx: &mut Ctx,
    gesellschafter: Option<Uuid>,
    einlage: bool,
) -> Result<Option<String>, Error> {
    if mandantenart(ctx).await? != "personengesellschaft" {
        return Ok(None);
    }
    let id = gesellschafter.ok_or_else(|| {
        validation(
            "a private booking of a Personengesellschaft names the Gesellschafter",
            "Eine Privatbuchung einer Personengesellschaft nennt den Gesellschafter.",
        )
        .next("Name the Gesellschafter (gesellschafter.liste for gesellschafter_id, or gesellschafter.anlegen first).")
        .next_de("Wähle den Gesellschafter, oder lege ihn zuerst an.")
    })?;
    let k: Option<(String, String)> =
        sqlx::query_as("select entnahme_konto, einlage_konto from gesellschafter where id = $1")
            .bind(id)
            .fetch_optional(ctx.db())
            .await?;
    let (e, i) = k.ok_or_else(|| not_found("Gesellschafter", "Diesen Gesellschafter"))?;
    Ok(Some(if einlage { i } else { e }))
}

/// "Privat ausgelegt" by a Gesellschafter: the Rückfrage "Wird der Betrag erstattet?". "nein"
/// (erstattet false) books the Gesellschafter's Einlage Konto; "ja" needs a Konto of the
/// liability, which is not configured: refused. None for other Mandanten.
pub(crate) async fn auslage(
    ctx: &mut Ctx,
    gesellschafter: Option<Uuid>,
    erstattet: Option<bool>,
) -> Result<Option<String>, Error> {
    let Some(konto) = privatkonto(ctx, gesellschafter, true).await? else {
        return Ok(None);
    };
    match erstattet {
        Some(false) => Ok(Some(konto)),
        Some(true) => Err(validation(
            "a reimbursed outlay of a Gesellschafter needs a Konto of the liability, which is not configured",
            "Eine Auslage, die dem Gesellschafter erstattet wird, braucht ein Konto für die Verbindlichkeit; es ist nicht eingerichtet.",
        )
        .next("That depends on your case. Decuma does not decide it. Book the outlay as Einlage (erstattet false), or book it by hand (buchung.buchen).")
        .next_de("Das hängt von deinem Fall ab. Decuma entscheidet das nicht. Buche die Auslage als Einlage (erstattet false) oder buche sie von Hand.")),
        None => Err(validation(
            "Is the amount reimbursed to the Gesellschafter? Answer with erstattet (false: it stays as Einlage)",
            "Wird der Betrag erstattet? Antworte mit erstattet (false: er bleibt als Einlage).",
        )),
    }
}
