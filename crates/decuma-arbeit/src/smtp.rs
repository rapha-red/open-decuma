//! The small SMTP receiver inside the binary (ADR 0014, 0030): RFC 5321 subset (EHLO/HELO,
//! MAIL, RCPT, DATA, RSET, NOOP, QUIT). It accepts mail only for existing addresses of the
//! receiving domain and refuses everything else during the dialogue: no relay, no mailbox.

use decuma_commands::{Code, Executor};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};

use crate::eingang::{EmailEmpfang, absender_erlaubt, zustellen};

const MAX_ZEILE: usize = 1000;

/// Serves the receiver until the task is dropped.
pub async fn dienen(listener: TcpListener, exec: Executor) {
    loop {
        let Ok((s, _)) = listener.accept().await else { continue };
        let exec = exec.clone();
        tokio::spawn(async move {
            if let Err(e) = sitzung(s, &exec).await {
                tracing::debug!(error = %e, "smtp session ended");
            }
        });
    }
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
            domain: None,
            max_bytes: 0,
        });
    let domain = empfang.domain.clone().unwrap_or_default();
    let (r, mut w) = s.into_split();
    let mut r = BufReader::new(r);
    w.write_all(format!("220 {domain} Decuma ESMTP\r\n").as_bytes()).await?;
    let mut von: Option<String> = None;
    let mut an: Vec<String> = vec![];
    let mut zeile = Vec::new();
    loop {
        zeile.clear();
        let n = (&mut r)
            .take(MAX_ZEILE as u64 + 2)
            .read_until(b'\n', &mut zeile)
            .await?;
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
                "250 OK".into()
            }
            "RCPT" => {
                let ziel = pfad(arg);
                let Some(v) = von.clone() else {
                    w.write_all(b"503 MAIL first\r\n").await?;
                    continue;
                };
                let in_domain = ziel.to_lowercase().ends_with(&format!("@{domain}")) && !domain.is_empty();
                match (in_domain, absender_erlaubt(exec, &ziel, &v).await) {
                    (true, Ok(Some(true))) => {
                        an.push(ziel);
                        "250 OK".into()
                    }
                    (true, Ok(Some(false))) => {
                        // Listed under the e-mail settings with its reason.
                        let _ = zustellen(exec, &ziel, &v, None, false).await;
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
                    zeile.clear();
                    let n = (&mut r)
                        .take(MAX_ZEILE as u64 + 2)
                        .read_until(b'\n', &mut zeile)
                        .await?;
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
                    antwort = match res {
                        Ok(x) if x["ergebnis"] == "abgelehnt" && x["grund"] == "zu_gross" => {
                            "552 message over the size limit".into()
                        }
                        Ok(x) if x["ergebnis"] == "abgelehnt" => {
                            format!("550 refused: {}", x["grund"].as_str().unwrap_or("refused"))
                        }
                        Ok(_) => antwort,
                        Err(e) if e.code == Code::NotFound => "550 no such user".into(),
                        Err(_) => "451 try again later".into(),
                    };
                }
                von = None;
                antwort
            }
            "RSET" => {
                von = None;
                an.clear();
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
