//! What a reading tells beside its fields: the outcome of the reading port (a question, no
//! Beleg, a page to capture again, flags), and the checks without a provider that every reading
//! passes (`reading_checks`). A field a check names is set to `bitte_pruefen` whatever the
//! provider said; a check that decides whether or where an amount is declared holds the case for
//! the person (ADR 0039): no Regel acts on it and nothing is booked without the person.

use chrono::NaiveDate;
use decuma_commands::{Ctx, Error, Sprache};
use decuma_core::{Betrag, Uuid};
pub use decuma_ports::{FlagCode, NotABelegKind, QuestionKind, ReadingFlag, ReadingOutcome, ReadingQuestion};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::eingang::{Belegart, Felder, Zustand};

/// The Rückfrage a reading question opens.
pub const QUESTION: &str = "reading_question";
/// The Rückfrage when the reading found no business document.
pub const NOT_A_BELEG: &str = "not_a_beleg";

/// What a check found; `fields` are the Belegdaten paths it names (`brutto`, `zeilen.0.steuer`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Finding {
    pub code: FindingCode,
    pub fields: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum FindingCode {
    /// Net plus tax is not gross on a line, or the lines do not add up to the Beleg's gross.
    SumMismatch,
    /// The tax of a line is not its net times its rate, rounded to the cent.
    TaxMismatch,
    /// No Steuerschlüssel of the rule data has the rate on the day of the supply.
    RateUnknown,
    /// The issuer's USt-IdNr. has not the format of its country (format only).
    UstIdnrFormat,
    /// A Belegdatum after today or very old, or a supply far from the Belegdatum.
    DateOutOfRange,
    /// The issuer is none of the Mandant's Geschäftspartner (informational).
    IssuerUnknown,
    /// The Mandant issued the Beleg itself: an outgoing invoice, never proposed as an expense.
    IssuerIsMandant,
    /// The kind of the Beleg was set from its total and the limit of a Kleinbetragsrechnung.
    KindByTotal,
    /// A Mahnung: no invoice, nothing is proposed to book.
    DunningNotice,
    /// A credit note correcting an invoice: nothing is proposed to book.
    CreditNote,
}

impl FindingCode {
    /// Decides whether or where an amount is declared: the case waits for the person
    /// (ADR 0039); no `case.ready`, so no Regel books it.
    pub fn gates(self) -> bool {
        !matches!(
            self,
            FindingCode::UstIdnrFormat | FindingCode::IssuerUnknown | FindingCode::KindByTotal
        )
    }

    pub fn as_str(self) -> &'static str {
        match self {
            FindingCode::SumMismatch => "sum_mismatch",
            FindingCode::TaxMismatch => "tax_mismatch",
            FindingCode::RateUnknown => "rate_unknown",
            FindingCode::UstIdnrFormat => "ust_idnr_format",
            FindingCode::DateOutOfRange => "date_out_of_range",
            FindingCode::IssuerUnknown => "issuer_unknown",
            FindingCode::IssuerIsMandant => "issuer_is_mandant",
            FindingCode::KindByTotal => "kind_by_total",
            FindingCode::DunningNotice => "dunning_notice",
            FindingCode::CreditNote => "credit_note",
        }
    }

    pub fn text(self) -> (&'static str, &'static str) {
        match self {
            FindingCode::SumMismatch => (
                "Net, tax and gross of this Beleg do not add up; check the amounts.",
                "Netto, Steuer und Brutto dieses Belegs gehen nicht auf; prüfe die Beträge.",
            ),
            FindingCode::TaxMismatch => (
                "The tax does not match net amount and rate; check tax and rate.",
                "Die Steuer passt nicht zu Nettobetrag und Steuersatz; prüfe Steuer und Steuersatz.",
            ),
            FindingCode::RateUnknown => (
                "There is no such tax rate on the day of the supply; check the rate.",
                "Diesen Steuersatz gibt es am Tag der Leistung nicht; prüfe den Steuersatz.",
            ),
            FindingCode::UstIdnrFormat => (
                "The issuer's USt-IdNr. does not have the format of its country; check it.",
                "Die USt-IdNr. des Ausstellers hat nicht das Format ihres Landes; prüfe sie.",
            ),
            FindingCode::DateOutOfRange => (
                "The Belegdatum lies in the future or far back, or the Leistungsdatum far from it; check both dates.",
                "Das Belegdatum liegt in der Zukunft oder weit zurück, oder das Leistungsdatum weit davon entfernt; prüfe beide Daten.",
            ),
            FindingCode::IssuerUnknown => (
                "The issuer is none of your Geschäftspartner yet.",
                "Der Aussteller ist noch keiner deiner Geschäftspartner.",
            ),
            FindingCode::IssuerIsMandant => (
                "You issued this Beleg yourself: an outgoing invoice is no expense. Record it as income, or check the issuer.",
                "Diesen Beleg hast du selbst ausgestellt: Eine Ausgangsrechnung ist keine Ausgabe. Erfasse sie als Einnahme oder prüfe den Aussteller.",
            ),
            FindingCode::KindByTotal => (
                "The kind of the Beleg follows from its total and the limit of a Kleinbetragsrechnung.",
                "Die Belegart folgt aus dem Gesamtbetrag und der Grenze der Kleinbetragsrechnung.",
            ),
            FindingCode::DunningNotice => (
                "A Mahnung is no invoice; Decuma proposes no Buchung for it. Book the invoice it reminds of.",
                "Eine Mahnung ist keine Rechnung; Decuma schlägt dafür keine Buchung vor. Buche die Rechnung, an die sie erinnert.",
            ),
            FindingCode::CreditNote => (
                "A credit note corrects an invoice; Decuma proposes no Buchung for it. Record it with the invoice it corrects.",
                "Eine Gutschrift korrigiert eine Rechnung; Decuma schlägt dafür keine Buchung vor. Erfasse sie zu der Rechnung, die sie korrigiert.",
            ),
        }
    }
}

/// What the checks compare against: rule data and Mandant data of the day.
#[derive(Clone, Debug)]
pub struct CheckContext {
    pub today: NaiveDate,
    /// The rates the Steuerschlüssel of the rule data know on the day of the supply.
    pub rates: Vec<Betrag>,
    /// The USt-IdNr. formats per country (rule data `ustid/format`).
    pub ust_formats: Vec<(String, Vec<String>)>,
    /// Names of the Mandant's Geschäftspartner.
    pub known_issuers: Vec<String>,
    /// The Mandant's own names (display name, Betriebe).
    pub mandant_names: Vec<String>,
    pub mandant_ust_idnr: Option<String>,
    /// A Belegdatum older than this many days is out of range.
    pub max_age_days: i64,
    /// A Leistungsdatum more than this many days from the Belegdatum is out of range.
    pub max_supply_gap_days: i64,
}

// ponytail: plausibility spans, no rule of law; configurable per installation if one asks.
pub const MAX_AGE_DAYS: i64 = 3653;
pub const MAX_SUPPLY_GAP_DAYS: i64 = 366;

fn same_name(a: &str, b: &str) -> bool {
    let n = |s: &str| {
        s.chars()
            .filter(|c| c.is_alphanumeric())
            .flat_map(char::to_lowercase)
            .collect::<String>()
    };
    let a = n(a);
    !a.is_empty() && a == n(b)
}

/// The checks without a provider; pure, for the open layer and for an embedding product.
pub fn reading_checks(f: &Felder, c: &CheckContext) -> Vec<Finding> {
    let mut out = vec![];
    let mut add = |code, fields: Vec<String>| out.push(Finding { code, fields });
    let cent = Betrag::new(1, 2);
    let mut summe = Some(Betrag::ZERO);
    for (i, z) in f.zeilen.iter().enumerate() {
        let p = |n: &str| format!("zeilen.{i}.{n}");
        let (netto, satz, steuer, brutto) = (
            z.netto.as_ref().map(|x| x.wert),
            z.steuersatz.as_ref().map(|x| x.wert),
            z.steuer.as_ref().map(|x| x.wert),
            z.brutto.as_ref().map(|x| x.wert),
        );
        if let (Some(n), Some(s), Some(b)) = (netto, steuer, brutto)
            && n + s != b
        {
            add(FindingCode::SumMismatch, vec![p("netto"), p("steuer"), p("brutto")]);
        }
        // The issuer rounds the tax to the cent, half up (Abschnitt 14.5 Abs. 20 Satz 3 UStAE); a
        // till computes it from the gross price (§ 35 Abs. 1 UStDV): either is no mismatch.
        // ponytail: a tax summed over rounded items may differ by a cent more; tolerate if seen.
        if let (Some(r), Some(s)) = (satz, steuer) {
            let aus_netto = netto.map(|n| crate::regeln::steuer_aus_netto(n, r));
            let aus_brutto = brutto.map(|b| crate::regeln::steuer_aus_brutto(b, r));
            if (aus_netto.is_some() || aus_brutto.is_some())
                && ![aus_netto, aus_brutto].iter().flatten().any(|x| (*x - s).abs() < cent)
            {
                add(FindingCode::TaxMismatch, vec![p("steuer"), p("steuersatz")]);
            }
        }
        if let Some(r) = satz
            && !r.is_zero()
            && !c.rates.iter().any(|x| x.normalize() == r.normalize())
        {
            add(FindingCode::RateUnknown, vec![p("steuersatz")]);
        }
        summe = match (summe, brutto.or_else(|| Some(netto? + steuer?))) {
            (Some(a), Some(b)) => Some(a + b),
            _ => None,
        };
    }
    if let (Some(s), Some(b)) = (summe, &f.brutto)
        && !f.zeilen.is_empty()
        && s != b.wert
    {
        add(FindingCode::SumMismatch, vec!["brutto".into()]);
    }
    if let Some(u) = &f.issuer_ust_idnr
        && !crate::partner::format_gueltig(&u.wert, &c.ust_formats)
    {
        add(FindingCode::UstIdnrFormat, vec!["issuer_ust_idnr".into()]);
    }
    let mut datum = vec![];
    let beleg = f.belegdatum.as_ref().map(|x| x.wert);
    let leistung = f.leistungsdatum.as_ref().map(|x| x.wert);
    if let Some(b) = beleg
        && (b > c.today || (c.today - b).num_days() > c.max_age_days)
    {
        datum.push("belegdatum".to_string());
    }
    // A supply after today is plausible (a ticket bought ahead; kb belegfunktion-und-aufbewahrung.md,
    // "Tag der Leistung, wenn der Beleg keinen nennt", Regel 6): only its distance to the Belegdatum counts.
    if let Some(l) = leistung
        && beleg.is_some_and(|b| (l - b).num_days().abs() > c.max_supply_gap_days)
    {
        datum.push("leistungsdatum".to_string());
    }
    if !datum.is_empty() {
        add(FindingCode::DateOutOfRange, datum);
    }
    let eigen = f
        .aussteller
        .as_ref()
        .is_some_and(|a| c.mandant_names.iter().any(|n| same_name(&a.wert, n)))
        || f.issuer_ust_idnr.as_ref().is_some_and(|u| {
            c.mandant_ust_idnr
                .as_deref()
                .is_some_and(|m| crate::partner::normalisieren(m) == crate::partner::normalisieren(&u.wert))
        });
    if eigen {
        add(FindingCode::IssuerIsMandant, vec!["aussteller".into()]);
    } else if let Some(a) = &f.aussteller
        && !c.known_issuers.iter().any(|n| same_name(&a.wert, n))
    {
        add(FindingCode::IssuerUnknown, vec![]);
    }
    match f.belegart.as_ref().map(|x| x.wert) {
        Some(Belegart::DunningNotice) => add(FindingCode::DunningNotice, vec![]),
        Some(Belegart::CreditNote) => add(FindingCode::CreditNote, vec![]),
        _ => {}
    }
    out
}

/// Sets the kind of a read invoice from its total (§ 33 Satz 1 UStDV, "nicht übersteigt"): up to
/// `limit` a `rechnung` is a `kleinbetragsrechnung`, above it a `kleinbetragsrechnung` is a
/// `rechnung`; the other kinds stay. A Kleinbetragsrechnung needs a rate on every line
/// (§ 33 Satz 1 Nr. 4 UStDV; not for § 13b, § 33 Satz 3 UStDV: a line without tax stays a
/// `rechnung`). True when it changed the kind.
pub fn kind_by_total(f: &mut Felder, limit: Betrag) -> bool {
    let Some(total) = f.brutto_gesamt() else {
        return false;
    };
    let mit_satz = !f.zeilen.is_empty()
        && f.zeilen
            .iter()
            .all(|z| z.steuersatz.as_ref().is_some_and(|s| s.wert > Betrag::ZERO));
    let Some(art) = f.belegart.as_mut() else {
        return false;
    };
    let neu = match art.wert {
        Belegart::Rechnung if total <= limit && mit_satz => Belegart::Kleinbetragsrechnung,
        Belegart::Kleinbetragsrechnung if total > limit => Belegart::Rechnung,
        _ => return false,
    };
    art.wert = neu;
    true
}

/// Splits `zeilen[0].netto` or `zeilen.0.netto` into its steps.
fn steps(path: &str) -> Vec<String> {
    path.replace('[', ".")
        .replace(']', "")
        .split('.')
        .filter(|s| !s.is_empty())
        .map(String::from)
        .collect()
}

fn at<'a>(v: &'a mut Value, path: &str) -> Option<&'a mut Value> {
    let mut v = v;
    for s in steps(path) {
        v = match s.parse::<usize>() {
            Ok(i) => v.get_mut(i)?,
            Err(_) => v.get_mut(&s)?,
        };
    }
    Some(v)
}

/// Sets every field the findings name to `bitte_pruefen`.
pub fn mark(f: &mut Felder, findings: &[Finding]) {
    let Ok(mut v) = serde_json::to_value(&*f) else {
        return;
    };
    for p in findings.iter().flat_map(|x| &x.fields) {
        if let Some(feld) = at(&mut v, p).filter(|x| x.get("zustand").is_some()) {
            feld["zustand"] = json!(Zustand::BittePruefen);
        }
    }
    if let Ok(neu) = serde_json::from_value(v) {
        *f = neu;
    }
}

/// The Belegdaten with `field` set to `value` as the person answered it; refused when the value
/// does not fit the field.
pub fn set_field(f: &Felder, field: &str, value: &str) -> Result<Felder, Error> {
    let mut v = serde_json::to_value(f).map_err(crate::internal)?;
    let st = steps(field);
    let mut ziel = &mut v;
    for (n, s) in st.iter().enumerate() {
        let next = st.get(n + 1).map(|x| x.parse::<usize>().is_ok());
        ziel = match s.parse::<usize>() {
            Ok(i) => {
                let a = ziel.as_array_mut().ok_or_else(|| unfit(field))?;
                while a.len() <= i {
                    a.push(json!({}));
                }
                &mut a[i]
            }
            Err(_) => {
                let o = ziel.as_object_mut().ok_or_else(|| unfit(field))?;
                o.entry(s.clone())
                    .or_insert(if next == Some(true) { json!([]) } else { json!({}) })
            }
        };
    }
    *ziel = json!({ "wert": value, "zustand": "gelesen" });
    serde_json::from_value(v).map_err(|_| unfit(field))
}

fn unfit(field: &str) -> Error {
    crate::validation(
        format!("the answer does not fit the field {field}"),
        format!("Die Antwort passt nicht zum Feld {field}."),
    )
    .next("Answer with one of the options, or with a value of the field's kind (a date as YYYY-MM-DD, an amount as 12.34).")
    .next_de("Antworte mit einer der Möglichkeiten oder mit einem passenden Wert (ein Datum, ein Betrag).")
}

/// A Hinweis shown with a Beleg: a flag of the reading or a finding of the checks.
#[derive(Clone, Debug, PartialEq, Serialize, schemars::JsonSchema)]
pub struct Hint {
    pub code: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub field: Option<String>,
    pub text: String,
}

fn flag_text(c: FlagCode) -> (&'static str, &'static str) {
    match c {
        FlagCode::ImagePartDiffers => (
            "The picture of the invoice differs from its data; check the difference.",
            "Das Bild der Rechnung weicht von ihren Daten ab; prüfe die Abweichung.",
        ),
        FlagCode::TaxShownWithoutBasis => (
            "The Beleg shows a tax amount the issuer may not be entitled to show; check the tax shown.",
            "Der Beleg weist eine Steuer aus, die der Aussteller womöglich nicht ausweisen darf; prüfe den Steuerausweis.",
        ),
        FlagCode::UsefulLifeChoice => (
            "This purchase needs a useful life; that is your choice.",
            "Für diese Anschaffung ist eine Nutzungsdauer zu wählen; das entscheidest du.",
        ),
        FlagCode::DescriptionTooVague => (
            "The Beleg describes the service only vaguely; check whether the description suffices.",
            "Der Beleg bezeichnet die Leistung nur ungenau; prüfe, ob die Bezeichnung reicht.",
        ),
        FlagCode::AlreadyPaid => (
            "The Beleg shows that it is paid already.",
            "Der Beleg zeigt, dass er schon bezahlt ist.",
        ),
        FlagCode::HandwrittenAddition => (
            "The Beleg carries a handwritten addition; check it.",
            "Auf dem Beleg steht eine handschriftliche Ergänzung; prüfe sie.",
        ),
        FlagCode::InvoiceToRequest => (
            "This Beleg is no invoice; request the invoice from the issuer.",
            "Dieser Beleg ist keine Rechnung; fordere die Rechnung beim Aussteller an.",
        ),
    }
}

fn code_of<T: Serialize>(c: &T) -> String {
    serde_json::to_value(c)
        .ok()
        .and_then(|v| v.as_str().map(String::from))
        .unwrap_or_default()
}

/// The Hinweise of a Beleg: the flags of its reading, then the findings on its current fields.
pub fn hints(outcome: Option<&ReadingOutcome>, findings: &[Finding], s: Sprache) -> Vec<Hint> {
    let mut h: Vec<Hint> = match outcome {
        Some(ReadingOutcome::Flagged { flags }) => flags
            .iter()
            .map(|f| {
                let (en, de) = flag_text(f.code);
                Hint {
                    code: code_of(&f.code),
                    field: f.field.clone(),
                    text: s.pick(en, de).into(),
                }
            })
            .collect(),
        _ => vec![],
    };
    h.extend(findings.iter().filter(|f| f.code != FindingCode::KindByTotal).map(|f| {
        let (en, de) = f.code.text();
        Hint {
            code: f.code.as_str().into(),
            field: f.fields.first().cloned(),
            text: s.pick(en, de).into(),
        }
    }));
    h
}

/// The context of the checks for Belegdaten `f` of the Mandant of `ctx`.
pub async fn check_context(ctx: &mut Ctx, f: &Felder) -> Result<CheckContext, Error> {
    let tag = crate::rechnungspruefung::pruef_tag(f, ctx.heute());
    let rates = match crate::regeln::schluessel(ctx, tag).await {
        Ok((_, s)) => s.into_iter().filter_map(|k| k.satz).collect(),
        Err(e) if e.code == decuma_commands::Code::Validation => vec![],
        Err(e) => return Err(e),
    };
    let ust_formats = crate::partner::ustid_formate(ctx).await?;
    let known_issuers: Vec<String> = sqlx::query_scalar("select name from geschaeftspartner")
        .fetch_all(ctx.db())
        .await?;
    let (name, ust): (Option<String>, Option<String>) =
        sqlx::query_as("select anzeigename, ust_idnr from mandant where mandant_id = $1")
            .bind(ctx.target.id())
            .fetch_optional(ctx.db())
            .await?
            .unwrap_or_default();
    let mut mandant_names: Vec<String> = sqlx::query_scalar("select bezeichnung from betrieb")
        .fetch_all(ctx.db())
        .await?;
    mandant_names.extend(name);
    Ok(CheckContext {
        today: ctx.heute(),
        rates,
        ust_formats,
        known_issuers,
        mandant_names,
        mandant_ust_idnr: ust,
        max_age_days: MAX_AGE_DAYS,
        max_supply_gap_days: MAX_SUPPLY_GAP_DAYS,
    })
}

/// The findings on Belegdaten `f` now.
pub(crate) async fn findings(ctx: &mut Ctx, f: &Felder) -> Result<Vec<Finding>, Error> {
    let c = check_context(ctx, f).await?;
    Ok(reading_checks(f, &c))
}

/// Applies the checks to Belegdaten about to be written: marks the fields, warns each code
/// (for the caller's log), and returns whether one of them holds the case for the person.
pub(crate) async fn apply(ctx: &mut Ctx, f: &mut Felder) -> Result<(bool, bool), Error> {
    let found = findings(ctx, f).await?;
    mark(f, &found);
    for x in &found {
        let (en, de) = x.code.text();
        ctx.warn(x.code.as_str(), en, de);
    }
    Ok((
        found.iter().any(|x| x.code.gates()),
        found.iter().any(|x| {
            matches!(
                x.code,
                FindingCode::IssuerIsMandant | FindingCode::DunningNotice | FindingCode::CreditNote
            )
        }),
    ))
}

/// The sentence of a reading question, by its kind.
fn question_text(k: QuestionKind) -> (&'static str, &'static str) {
    match k {
        QuestionKind::SupplyDate => ("When was the service performed?", "Wann wurde die Leistung erbracht?"),
        QuestionKind::TaxAmount => (
            "Which tax amount does the Beleg show?",
            "Welchen Steuerbetrag weist der Beleg aus?",
        ),
        QuestionKind::Category => ("What was this expense for?", "Wofür war diese Ausgabe?"),
        QuestionKind::AssetKind => ("What was purchased?", "Was wurde angeschafft?"),
        QuestionKind::Hospitality => (
            "Whom did you host, and on what occasion?",
            "Wen hast du bewirtet, und aus welchem Anlass?",
        ),
        QuestionKind::DocumentKind => ("What kind of Beleg is this?", "Was für ein Beleg ist das?"),
    }
}

/// Opens the Rückfrage of a reading question on the case.
pub(crate) async fn open_question(
    ctx: &mut Ctx,
    vorgang: Uuid,
    beleg: Uuid,
    q: &ReadingQuestion,
) -> Result<Uuid, Error> {
    let (en, de) = question_text(q.kind);
    let keys: Vec<&str> = q.options.iter().map(|o| o.key.as_str()).collect();
    let texte: serde_json::Map<String, Value> = q.options.iter().map(|o| (o.key.clone(), json!(o.text_de))).collect();
    let texte_en: serde_json::Map<String, Value> =
        q.options.iter().map(|o| (o.key.clone(), json!(o.text_en))).collect();
    let id = crate::eingang::rueckfrage_anlegen(
        ctx,
        vorgang,
        QUESTION,
        &keys,
        json!({
            "frage_de": de, "frage_en": en, "beleg_id": beleg, "question_kind": q.kind,
            "field": q.field, "free_text": q.free_text, "proposed": q.proposed,
            "antwort_texte_de": texte, "antwort_texte_en": texte_en,
        }),
    )
    .await?;
    Ok(id)
}

/// Opens the Rückfrage "Ist das ein Beleg?" after the reading found none.
pub(crate) async fn open_not_a_beleg(ctx: &mut Ctx, vorgang: Uuid, k: NotABelegKind) -> Result<Uuid, Error> {
    let (en, de) = match k {
        NotABelegKind::PrivatePhoto => ("a private photo", "ein privates Foto"),
        NotABelegKind::Advertising => ("advertising", "Werbung"),
        NotABelegKind::EmptyPage => ("an empty page", "eine leere Seite"),
        NotABelegKind::Other => ("no business document", "kein Geschäftsdokument"),
    };
    crate::eingang::rueckfrage_anlegen(
        ctx,
        vorgang,
        NOT_A_BELEG,
        &["not_a_beleg", "is_a_beleg"],
        json!({
            "frage_de": format!("Das sieht nicht nach einem Beleg aus ({de}). Stimmt das?"),
            "frage_en": format!("This does not look like a Beleg ({en}). Is that right?"),
            "reason": k,
            "antwort_texte_en": { "not_a_beleg": "Right, no Beleg", "is_a_beleg": "It is a Beleg" },
            "antwort_texte_de": { "not_a_beleg": "Stimmt, kein Beleg", "is_a_beleg": "Doch, das ist ein Beleg" },
        }),
    )
    .await
}

/// Answers a reading question: the answer (an option key, or the typed text) is written to its
/// field as a record of the person, the checks run again, and the case continues as after a
/// reading (Vorschlag, state, `case.ready`).
pub(crate) async fn answer(ctx: &mut Ctx, rueckfrage: Uuid, vorgang: Uuid, antwort: &str) -> Result<(), Error> {
    let bezug: Value = sqlx::query_scalar("select coalesce(bezug, '{}'::jsonb) from rueckfrage where id = $1")
        .bind(rueckfrage)
        .fetch_one(ctx.db())
        .await?;
    let antworten: Vec<String> = sqlx::query_scalar("select antworten from rueckfrage where id = $1")
        .bind(rueckfrage)
        .fetch_one(ctx.db())
        .await
        .map(|v: Value| serde_json::from_value(v).unwrap_or_default())?;
    let frei = bezug["free_text"].as_bool().unwrap_or(false);
    if antwort.trim().is_empty() || (!frei && !antworten.iter().any(|a| a == antwort)) {
        return Err(crate::validation(
            format!(
                "{antwort} is no answer to this Rückfrage; answers: {}",
                antworten.join(", ")
            ),
            format!(
                "{antwort} ist keine Antwort auf diese Rückfrage; Antworten: {}",
                antworten.join(", ")
            ),
        ));
    }
    let beleg: Uuid = bezug["beleg_id"]
        .as_str()
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| crate::internal("reading question without beleg_id"))?;
    let alt = crate::eingang::verlauf(ctx, beleg)
        .await?
        .into_iter()
        .next()
        .map(|d| d.felder)
        .unwrap_or_default();
    let mut felder = match bezug["field"].as_str() {
        Some(field) => set_field(&alt, field, antwort.trim())?,
        None => alt,
    };
    sqlx::query("update rueckfrage set zustand = 'beantwortet', antwort = $2, beantwortet_am = $3 where id = $1")
        .bind(rueckfrage)
        .bind(antwort)
        .bind(ctx.now)
        .execute(ctx.db())
        .await?;
    let (gesperrt, kein_vorschlag) = apply(ctx, &mut felder).await?;
    let begruendung = ctx.begruendung().map(str::to_owned);
    crate::eingang::belegdaten_schreiben(ctx, beleg, "person", &felder, begruendung.as_deref()).await?;
    crate::eingang::abschliessen(ctx, beleg, vorgang, &felder, gesperrt, kein_vorschlag).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::eingang::{Feld, ZeileFelder};

    fn b(s: &str) -> Betrag {
        s.parse().unwrap()
    }
    fn feld<T>(wert: T) -> Option<Feld<T>> {
        Some(Feld {
            wert,
            zustand: Zustand::Gelesen,
        })
    }

    #[test]
    fn set_field_writes_a_line_and_mark_names_it() {
        let f = Felder {
            zeilen: vec![ZeileFelder {
                netto: feld(b("10")),
                ..Default::default()
            }],
            ..Default::default()
        };
        let g = set_field(&f, "zeilen[0].kategorie", "buerobedarf").unwrap();
        assert_eq!(g.zeilen[0].kategorie.as_ref().unwrap().wert, "buerobedarf");
        let g = set_field(&g, "leistungsdatum", "2026-03-01").unwrap();
        assert_eq!(g.leistungsdatum.as_ref().unwrap().wert.to_string(), "2026-03-01");
        assert!(set_field(&g, "brutto", "viel").is_err());
        let mut g = g;
        mark(
            &mut g,
            &[Finding {
                code: FindingCode::SumMismatch,
                fields: vec!["zeilen.0.netto".into()],
            }],
        );
        assert_eq!(g.zeilen[0].netto.as_ref().unwrap().zustand, Zustand::BittePruefen);
    }
}
