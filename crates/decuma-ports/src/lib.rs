//! Ports: the small traits through which an installation reaches outside itself, each with an
//! open provider (ADR 0008): the mail port, and the OCR port with its fake.

use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};

use lettre::message::header::ContentType;
use lettre::message::{Attachment, Mailbox, MultiPart, SinglePart};
use lettre::transport::smtp::authentication::Credentials;
use lettre::{AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor};

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// One outgoing message, plain text, with optional files.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize)]
pub struct Nachricht {
    pub an: String,
    pub betreff: String,
    pub text: String,
    /// The one link the message carries, for the dev sink and the operator's log.
    pub link: Option<String>,
    /// The display name of the sender (the address is the installation's own).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub absender_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub antwort_an: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub anhaenge: Vec<Anhang>,
}

/// A file attached to a message; the dev sink shows name, type and size.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct Anhang {
    pub name: String,
    pub medientyp: String,
    pub groesse: usize,
    #[serde(skip)]
    pub inhalt: Vec<u8>,
}

/// Sends mail. `Err` carries the mail server's answer when it refuses the message.
pub trait Post: Send + Sync {
    fn senden<'a>(&'a self, n: &'a Nachricht) -> BoxFuture<'a, Result<(), String>>;
    /// False for the operator's log: no mail reaches anyone.
    fn zustellt(&self) -> bool {
        true
    }
}

/// The mail port of the installation, as a service of the command layer.
#[derive(Clone)]
pub struct Postausgang(pub Arc<dyn Post>);

/// Plain SMTP with any mail account.
pub struct Smtp {
    transport: AsyncSmtpTransport<Tokio1Executor>,
    von: Mailbox,
}

impl Smtp {
    /// From the environment: `DECUMA_SMTP_HOST`, `DECUMA_SMTP_PORT`, `DECUMA_SMTP_ENCRYPTION`
    /// (`tls`, `starttls` (default) or `none`), `DECUMA_SMTP_USER`, `DECUMA_SMTP_PASSWORD`,
    /// `DECUMA_SMTP_FROM`. None when no host is set.
    pub fn from_env() -> Result<Option<Self>, String> {
        Self::from_vars(|k| std::env::var(k).ok().filter(|v| !v.is_empty()))
    }

    pub fn from_vars(var: impl Fn(&str) -> Option<String>) -> Result<Option<Self>, String> {
        let Some(host) = var("DECUMA_SMTP_HOST") else {
            return Ok(None);
        };
        let err = |e: lettre::transport::smtp::Error| format!("DECUMA_SMTP_HOST: {e}");
        let mut b = match var("DECUMA_SMTP_ENCRYPTION").as_deref().unwrap_or("starttls") {
            "tls" => AsyncSmtpTransport::<Tokio1Executor>::relay(&host).map_err(err)?,
            "starttls" => AsyncSmtpTransport::<Tokio1Executor>::starttls_relay(&host).map_err(err)?,
            "none" => AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous(&host),
            other => {
                return Err(format!(
                    "DECUMA_SMTP_ENCRYPTION is tls, starttls or none, not {other:?}"
                ));
            }
        };
        if let Some(port) = var("DECUMA_SMTP_PORT") {
            b = b.port(
                port.parse()
                    .map_err(|_| format!("DECUMA_SMTP_PORT: {port:?} is no port"))?,
            );
        }
        if let Some(user) = var("DECUMA_SMTP_USER") {
            b = b.credentials(Credentials::new(user, var("DECUMA_SMTP_PASSWORD").unwrap_or_default()));
        }
        let von = var("DECUMA_SMTP_FROM").ok_or("DECUMA_SMTP_FROM is required with DECUMA_SMTP_HOST")?;
        let von = von.parse().map_err(|e| format!("DECUMA_SMTP_FROM: {e}"))?;
        Ok(Some(Self {
            transport: b.build(),
            von,
        }))
    }
}

impl Post for Smtp {
    fn senden<'a>(&'a self, n: &'a Nachricht) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(async move {
            let an: Mailbox = n.an.parse().map_err(|e| format!("recipient: {e}"))?;
            let von = match &n.absender_name {
                Some(name) => Mailbox::new(Some(name.clone()), self.von.email.clone()),
                None => self.von.clone(),
            };
            let mut b = Message::builder().from(von).to(an).subject(&n.betreff);
            if let Some(r) = &n.antwort_an {
                b = b.reply_to(r.parse().map_err(|e| format!("reply-to: {e}"))?);
            }
            let m = if n.anhaenge.is_empty() {
                b.header(ContentType::TEXT_PLAIN).body(n.text.clone())
            } else {
                let mut teile = MultiPart::mixed().singlepart(SinglePart::plain(n.text.clone()));
                for a in &n.anhaenge {
                    let typ = ContentType::parse(&a.medientyp).map_err(|e| e.to_string())?;
                    teile = teile.singlepart(Attachment::new(a.name.clone()).body(a.inhalt.clone(), typ));
                }
                b.multipart(teile)
            }
            .map_err(|e| e.to_string())?;
            self.transport.send(m).await.map(|_| ()).map_err(|e| e.to_string())
        })
    }
}

/// Without an SMTP server: the link goes to the operator's log (a self-hosted single user).
pub struct Protokoll;

impl Post for Protokoll {
    fn zustellt(&self) -> bool {
        false
    }
    fn senden<'a>(&'a self, n: &'a Nachricht) -> BoxFuture<'a, Result<(), String>> {
        tracing::warn!(an = %n.an, betreff = %n.betreff, link = n.link.as_deref().unwrap_or("-"), "no SMTP server configured; mail not sent");
        Box::pin(async { Ok(()) })
    }
}

/// The sink of `decuma dev` and the tests: keeps every message, listed by `GET /dev/post`.
/// Addresses set with `abweisen` are refused as a mail server would (`PUT /dev/post/abweisen`).
#[derive(Default)]
pub struct Sammler(Mutex<Vec<Nachricht>>, Mutex<Vec<String>>);

impl Sammler {
    pub fn liste(&self) -> Vec<Nachricht> {
        self.0.lock().expect("sink lock").clone()
    }
    pub fn abweisen(&self, an: &str) {
        self.1.lock().expect("sink lock").push(an.to_string());
    }
}

impl Post for Sammler {
    fn senden<'a>(&'a self, n: &'a Nachricht) -> BoxFuture<'a, Result<(), String>> {
        let abgewiesen = self.1.lock().expect("sink lock").contains(&n.an);
        if !abgewiesen {
            self.0.lock().expect("sink lock").push(n.clone());
        }
        Box::pin(async move {
            if abgewiesen {
                Err("550 5.1.1 mailbox unavailable (dev sink)".into())
            } else {
                Ok(())
            }
        })
    }
}

/// One page of a Beleg handed to the reading port.
pub struct Seite {
    /// SHA-256 of the content, hex.
    pub hash: String,
    pub medientyp: String,
    pub inhalt: Vec<u8>,
}

/// The OCR port: reads the fields of a Beleg. The answer is the `felder` object of a Belegdaten
/// record (each field `{wert, zustand}`), or None when nothing could be read. The only provider
/// of the open build is the fake of `decuma dev`; the generic HTTP provider follows with the ports
/// ticket. Without a provider a Beleg is stored unread.
pub trait Lesen: Send + Sync {
    fn lesen<'a>(&'a self, seiten: &'a [Seite]) -> BoxFuture<'a, Result<Option<serde_json::Value>, String>>;
}

/// The reading port of the installation, as a service of the command layer.
#[derive(Clone)]
pub struct Lesung(pub Arc<dyn Lesen>);

/// The fake of `decuma dev` and the tests: answers with what was set for the hash of a Beleg's
/// first page (`PUT /dev/lesung/{hash}`), else nothing; keeps every answer for `GET /dev/lesung`.
#[derive(Default)]
pub struct LesungFake {
    antworten: Mutex<std::collections::HashMap<String, serde_json::Value>>,
    gelesen: Mutex<Vec<serde_json::Value>>,
}

impl LesungFake {
    pub fn setzen(&self, hash: &str, felder: serde_json::Value) {
        self.antworten
            .lock()
            .expect("fake lock")
            .insert(hash.to_string(), felder);
    }
    pub fn gelesen(&self) -> Vec<serde_json::Value> {
        self.gelesen.lock().expect("fake lock").clone()
    }
}

impl Lesen for LesungFake {
    fn lesen<'a>(&'a self, seiten: &'a [Seite]) -> BoxFuture<'a, Result<Option<serde_json::Value>, String>> {
        let hash = seiten.first().map(|s| s.hash.clone()).unwrap_or_default();
        let antwort = self.antworten.lock().expect("fake lock").get(&hash).cloned();
        if let Some(felder) = &antwort {
            self.gelesen
                .lock()
                .expect("fake lock")
                .push(serde_json::json!({ "hash": hash, "felder": felder }));
        }
        Box::pin(async move { Ok(antwort) })
    }
}

/// One Hinweis a provider derived from reading a Beleg: a title, the norm, and the proposed
/// Angabe (`{art, bezug?, werte}` as `angabe.setzen` takes it). Its effect in euro is never the
/// provider's: the engine computes it.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct HinweisVorschlag {
    pub titel: String,
    pub norm: String,
    pub vorschlag: serde_json::Value,
}

/// The port for Hinweise from a reading (Privat 1): reads the pages of one Beleg of the
/// Einkommensteuererklärung of `jahr`, with the household's Angaben for context, and proposes
/// Hinweise. Open build: only the fake of `decuma dev`; a hosted or self-hosted provider with its
/// own model endpoint plugs in here. Without a provider only rule-computed Hinweise exist. `Err`
/// is a reading the provider refused or could not do, in words for the person.
pub trait HinweisQuelle: Send + Sync {
    fn hinweise<'a>(
        &'a self,
        jahr: i32,
        angaben: &'a serde_json::Value,
        seiten: &'a [Seite],
    ) -> BoxFuture<'a, Result<Vec<HinweisVorschlag>, String>>;
}

/// The Hinweis port of the installation, as a service of the command layer.
#[derive(Clone)]
pub struct Hinweisquelle(pub Arc<dyn HinweisQuelle>);

/// The fake of `decuma dev` and the tests: answers with what was set for the hash of a Beleg's
/// first page (`PUT /dev/hinweisquelle/{hash}`), else no Hinweis.
#[derive(Default)]
pub struct HinweisquelleFake(Mutex<std::collections::HashMap<String, Vec<HinweisVorschlag>>>);

impl HinweisquelleFake {
    pub fn setzen(&self, hash: &str, hinweise: Vec<HinweisVorschlag>) {
        self.0.lock().expect("fake lock").insert(hash.to_string(), hinweise);
    }
}

impl HinweisQuelle for HinweisquelleFake {
    fn hinweise<'a>(
        &'a self,
        _: i32,
        _: &'a serde_json::Value,
        seiten: &'a [Seite],
    ) -> BoxFuture<'a, Result<Vec<HinweisVorschlag>, String>> {
        let hash = seiten.first().map(|s| s.hash.as_str()).unwrap_or_default();
        let antwort = self.0.lock().expect("fake lock").get(hash).cloned().unwrap_or_default();
        Box::pin(async move { Ok(antwort) })
    }
}

#[cfg(test)]
mod tests {
    use super::Smtp;

    #[test]
    fn smtp_configuration_from_the_environment() {
        let vars = |pairs: &'static [(&'static str, &'static str)]| {
            move |k: &str| pairs.iter().find(|(n, _)| *n == k).map(|(_, v)| v.to_string())
        };
        assert!(Smtp::from_vars(vars(&[])).unwrap().is_none(), "no host, no SMTP");
        assert!(
            Smtp::from_vars(vars(&[("DECUMA_SMTP_HOST", "mail.example.com")])).is_err(),
            "sender required"
        );
        let bad = Smtp::from_vars(vars(&[
            ("DECUMA_SMTP_HOST", "mail.example.com"),
            ("DECUMA_SMTP_ENCRYPTION", "ssl"),
        ]));
        assert!(bad.is_err());
        let ok = Smtp::from_vars(vars(&[
            ("DECUMA_SMTP_HOST", "mail.example.com"),
            ("DECUMA_SMTP_ENCRYPTION", "tls"),
            ("DECUMA_SMTP_PORT", "2465"),
            ("DECUMA_SMTP_USER", "decuma"),
            ("DECUMA_SMTP_FROM", "Decuma <noreply@example.com>"),
        ]));
        assert!(ok.unwrap().is_some());
    }
}

/// The result of sending a released Meldungsstand on a way.
#[derive(Clone, Debug, PartialEq)]
pub enum Sendung {
    /// The way handed the Meldung to a person (by hand): the Übermittlung waits for the
    /// Transferticket. `protokoll` is what the way rendered.
    Begonnen { protokoll: serde_json::Value },
    Angenommen {
        transferticket: String,
        protokoll: serde_json::Value,
    },
    Abgelehnt {
        grund: String,
        protokoll: serde_json::Value,
    },
}

/// A way to transmit a Meldung (ADR 0009, architecture section 7). The Freigabe check, the
/// storage of Transferticket and protocol and the change to übermittelt live above the port and
/// are the same for every way.
pub trait Uebermittlungsweg: Send + Sync {
    /// Stable name (`von_hand`).
    fn name(&self) -> &'static str;
    /// German label for the Freigabe screen.
    fn bezeichnung(&self) -> &'static str;
    /// The Meldungsarten it serves.
    fn meldungsarten(&self) -> &'static [&'static str];
    /// Dry run on a released Meldungsstand; Err names what the way cannot take.
    fn pruefen<'a>(&'a self, stand: &'a serde_json::Value) -> BoxFuture<'a, Result<(), String>>;
    /// Sends the Meldungsstand with its input sheet.
    fn senden<'a>(
        &'a self,
        stand: &'a serde_json::Value,
        eingabeblatt: &'a serde_json::Value,
    ) -> BoxFuture<'a, Sendung>;
}

/// "Von Hand in Mein ELSTER": sending renders the input sheet; the person types it into the
/// portal and enters the Transferticket.
pub struct VonHand;

impl Uebermittlungsweg for VonHand {
    fn name(&self) -> &'static str {
        "von_hand"
    }
    fn bezeichnung(&self) -> &'static str {
        "Über Mein ELSTER: von Hand"
    }
    fn meldungsarten(&self) -> &'static [&'static str] {
        &["umsatzsteuer_voranmeldung"]
    }
    fn pruefen<'a>(&'a self, _: &'a serde_json::Value) -> BoxFuture<'a, Result<(), String>> {
        Box::pin(async { Ok(()) })
    }
    fn senden<'a>(&'a self, _: &'a serde_json::Value, eingabeblatt: &'a serde_json::Value) -> BoxFuture<'a, Sendung> {
        Box::pin(async move {
            Sendung::Begonnen {
                protokoll: eingabeblatt.clone(),
            }
        })
    }
}

/// The ways of the installation, as a service of the command layer.
#[derive(Clone)]
pub struct Uebermittlungswege(pub Vec<Arc<dyn Uebermittlungsweg>>);

/// A confirmation query of a foreign USt-IdNr. (§ 18e UStG; the fields of the eVATR interface of
/// the BZSt, kb umsatzsteuer/ust-idnr-pruefung.md). With `firmenname` and `ort` it is qualified.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Bestaetigungsanfrage {
    pub anfragende_ustid: String,
    pub angefragte_ustid: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub firmenname: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ort: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plz: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub strasse: Option<String>,
}

/// The confirmation service. `Ok` is the record the service answered, unchanged (its `status`
/// decides, not the HTTP code); `Err` no answer (unreachable, timeout).
pub trait UstId: Send + Sync {
    fn abfragen<'a>(&'a self, a: &'a Bestaetigungsanfrage) -> BoxFuture<'a, Result<serde_json::Value, String>>;
}

/// The service and its name as the record states it (`fake`, `bzst`).
#[derive(Clone)]
pub struct UstIdPruefung(pub Arc<dyn UstId>, pub &'static str);

/// The fake of `decuma dev`: a number ending in `000` is not issued (evatr-2001), one ending in
/// `999` gets no answer; any other is valid, each sent field matching (A), the others not asked (C).
pub struct UstIdFake;

impl UstId for UstIdFake {
    fn abfragen<'a>(&'a self, a: &'a Bestaetigungsanfrage) -> BoxFuture<'a, Result<serde_json::Value, String>> {
        Box::pin(async move {
            if a.angefragte_ustid.ends_with("999") {
                return Err("no answer (fake)".into());
            }
            if a.angefragte_ustid.ends_with("000") {
                return Ok(serde_json::json!({ "id": "fake", "status": "evatr-2001" }));
            }
            let abgleich = |f: &Option<String>| if f.is_some() { "A" } else { "C" };
            Ok(serde_json::json!({
                "id": "fake",
                "status": "evatr-0000",
                "ergFirmenname": abgleich(&a.firmenname),
                "ergOrt": abgleich(&a.ort),
                "ergPlz": abgleich(&a.plz),
                "ergStrasse": abgleich(&a.strasse),
            }))
        })
    }
}
