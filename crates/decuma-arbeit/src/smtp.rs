//! The small SMTP receiver inside the binary (ADR 0014, 0030): RFC 5321 subset (EHLO/HELO,
//! MAIL, RCPT, DATA, RSET, NOOP, QUIT). It accepts mail only for existing addresses of the
//! receiving domain and refuses everything else during the dialogue: no relay, no mailbox.

use std::sync::Arc;
use std::time::Duration;

use decuma_commands::{Code, Executor};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Semaphore;

use crate::eingang::{EmailEmpfang, absender_erlaubt, zustellen};

const MAX_ZEILE: usize = 1000;
/// The port is open to the internet: an idle client is dropped (RFC 5321 4.5.3.2: 5 minutes),
/// sessions at once are capped, and so are the recipients of one message (4.5.3.1.8: 100).
const ZEITLIMIT: Duration = Duration::from_secs(300);
const MAX_SITZUNGEN: usize = 64;
const MAX_EMPFAENGER: usize = 100;

/// Serves the receiver until the task is dropped.
pub async fn dienen(listener: TcpListener, exec: Executor) {
    let frei = Arc::new(Semaphore::new(MAX_SITZUNGEN));
    loop {
        let Ok(platz) = frei.clone().acquire_owned().await else {
            return;
        };
        let Ok((s, _)) = listener.accept().await else { continue };
        let exec = exec.clone();
        tokio::spawn(async move {
            if let Err(e) = sitzung(s, &exec).await {
                tracing::debug!(error = %e, "smtp session ended");
            }
            drop(platz);
        });
    }
}

/// One line of at most `MAX_ZEILE` bytes, or a timeout error after `dauer` without one.
async fn zeile_lesen<R: AsyncBufRead + Unpin>(
    r: &mut R,
    zeile: &mut Vec<u8>,
    dauer: Duration,
) -> std::io::Result<usize> {
    zeile.clear();
    tokio::time::timeout(dauer, (&mut *r).take(MAX_ZEILE as u64 + 2).read_until(b'\n', zeile))
        .await
        .map_err(|_| std::io::Error::new(std::io::ErrorKind::TimedOut, "smtp client idle"))?
}

fn pfad(arg: &str) -> String {
    let a = arg.split_once(':').map_or("", |x| x.1).trim();
    let a = a.split_whitespace().next().unwrap_or_default();
    a.trim_start_matches('<').trim_end_matches('>').to_string()
}

async fn sitzung(s: TcpStream, exec: &Executor) -> std::io::Result<()> {
    let empfang = exec
        .services
        .get::<EmailEmpfang>()
        .map(|e| (*e).clone())
        .unwrap_or(EmailEmpfang {
            authserv_id: None,
            domain: None,
            max_bytes: 0,
        });
    let domain = empfang.domain.clone().unwrap_or_default();
    let (r, mut w) = s.into_split();
    let mut r = BufReader::new(r);
    w.write_all(format!("220 {domain} Decuma ESMTP\r\n").as_bytes()).await?;
    let mut von: Option<String> = None;
    let mut an: Vec<String> = vec![];
    // RCPT commands of this message, accepted or not (each refusal is recorded).
    let mut rcpt = 0;
    let mut zeile = Vec::new();
    loop {
        let n = zeile_lesen(&mut r, &mut zeile, ZEITLIMIT).await?;
        if n == 0 {
            return Ok(());
        }
        let text = String::from_utf8_lossy(&zeile).trim_end().to_string();
        let (verb, arg) = text.split_once(' ').unwrap_or((&text, ""));
        let antwort = match verb.to_ascii_uppercase().as_str() {
            "EHLO" => format!("250-{domain}\r\n250 SIZE {}", empfang.max_bytes),
            "HELO" => format!("250 {domain}"),
            "MAIL" => {
                von = Some(pfad(arg));
                an.clear();
                rcpt = 0;
                "250 OK".into()
            }
            "RCPT" => {
                let ziel = pfad(arg);
                let Some(v) = von.clone() else {
                    w.write_all(b"503 MAIL first\r\n").await?;
                    continue;
                };
                rcpt += 1;
                if rcpt > MAX_EMPFAENGER {
                    w.write_all(b"452 too many recipients\r\n").await?;
                    continue;
                }
                let in_domain = ziel.to_lowercase().ends_with(&format!("@{domain}")) && !domain.is_empty();
                match (in_domain, absender_erlaubt(exec, &ziel, &v).await) {
                    (true, Ok(Some(true))) => {
                        an.push(ziel);
                        "250 OK".into()
                    }
                    (true, Ok(Some(false))) => {
                        // Listed under the e-mail settings with its reason, once per sender and hour.
                        if !crate::eingang::kuerzlich_abgelehnt(exec, &ziel, &v)
                            .await
                            .unwrap_or(true)
                        {
                            let _ = zustellen(exec, &ziel, &v, None, false).await;
                        }
                        "550 sender not accepted for this address".into()
                    }
                    (_, Ok(_)) => "550 no such user".into(),
                    (_, Err(_)) => "451 try again later".into(),
                }
            }
            "DATA" => {
                if an.is_empty() {
                    w.write_all(b"554 no valid recipients\r\n").await?;
                    continue;
                }
                w.write_all(b"354 end with <CRLF>.<CRLF>\r\n").await?;
                let mut daten = Vec::new();
                let mut zu_gross = false;
                loop {
                    let n = zeile_lesen(&mut r, &mut zeile, ZEITLIMIT).await?;
                    if n == 0 {
                        return Ok(());
                    }
                    if zeile == b".\r\n" || zeile == b".\n" {
                        break;
                    }
                    let l = if zeile.starts_with(b"..") {
                        &zeile[1..]
                    } else {
                        &zeile[..]
                    };
                    if daten.len() + l.len() > empfang.max_bytes {
                        zu_gross = true;
                    } else if !zu_gross {
                        daten.extend_from_slice(l);
                    }
                }
                let v = von.clone().unwrap_or_default();
                let mut antwort = "250 OK".to_string();
                for ziel in an.drain(..) {
                    let res = zustellen(exec, &ziel, &v, (!zu_gross).then_some(&daten[..]), zu_gross).await;
                    // One recipient later: the whole message comes again (who has it already knows it).
                    antwort = match res {
                        _ if antwort.starts_with("451") => antwort,
                        Ok(x) if x["result"] == "abgelehnt" && x["reason"] == "zu_gross" => {
                            "552 message over the size limit".into()
                        }
                        // The sender is a third party: a refusal is neutral, its reason stays with
                        // the Mandant (a policy may name the plan or a limit).
                        Ok(x) if x["result"] == "abgelehnt" => "550 5.7.1 refused".into(),
                        Ok(_) => antwort,
                        Err(e) if e.code == Code::NotFound => "550 no such user".into(),
                        // A refusal (a policy or limit, an invalid message) is permanent, so the
                        // sender does not retry; a policy's refusal is recorded for the Mandant.
                        Err(e) if matches!(e.code, Code::NotAllowed | Code::NeedsHuman | Code::Validation) => {
                            if e.code != Code::Validation {
                                let _ = crate::eingang::policy_refusal_record(exec, &ziel, &v, &daten, &e).await;
                            }
                            "550 5.7.1 refused".into()
                        }
                        Err(_) => "451 try again later".into(),
                    };
                }
                von = None;
                rcpt = 0;
                antwort
            }
            "RSET" => {
                von = None;
                an.clear();
                rcpt = 0;
                "250 OK".into()
            }
            "NOOP" => "250 OK".into(),
            "QUIT" => {
                w.write_all(b"221 bye\r\n").await?;
                return Ok(());
            }
            _ => "502 command not implemented".into(),
        };
        w.write_all(format!("{antwort}\r\n").as_bytes()).await?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn an_idle_client_is_dropped() {
        let (_client, server) = tokio::io::duplex(64);
        let mut r = BufReader::new(server);
        let e = zeile_lesen(&mut r, &mut vec![], Duration::from_millis(20))
            .await
            .unwrap_err();
        assert_eq!(e.kind(), std::io::ErrorKind::TimedOut);
    }
}
