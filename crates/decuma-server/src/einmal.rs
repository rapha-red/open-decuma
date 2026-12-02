//! What the server commands of a self-hosted installation check and print (ADR 0036): the
//! public address before `serve` starts, and one-time links only to a terminal.

use std::net::IpAddr;

/// Refuses plain http on an address outside this machine and the home network: passwords and the
/// session would cross the internet unencrypted. https, loopback, private and link-local
/// addresses, `localhost` and the names of home networks pass.
pub fn adresse_pruefen(url: &str) -> Result<(), String> {
    let Some(rest) = url.trim().strip_prefix("http://") else {
        return if url.trim().starts_with("https://") {
            Ok(())
        } else {
            Err(format!(
                "  FIX   DECUMA_PUBLIC_URL={url} is no http:// or https:// address. Set the address people open, like https://decuma.example.com."
            ))
        };
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let host = match authority.strip_prefix('[') {
        Some(v6) => v6.split(']').next().unwrap_or_default(),
        None => authority.rsplit_once(':').map_or(authority, |(h, _)| h),
    }
    .to_ascii_lowercase();
    let nah = match host.parse::<IpAddr>() {
        Ok(IpAddr::V4(a)) => a.is_loopback() || a.is_private() || a.is_link_local(),
        Ok(IpAddr::V6(a)) => {
            let s = a.segments()[0];
            a.is_loopback() || s & 0xfe00 == 0xfc00 || s & 0xffc0 == 0xfe80
        }
        Err(_) => {
            host == "localhost"
                || [".localhost", ".local", ".lan", ".home.arpa", ".internal", ".fritz.box"]
                    .iter()
                    .any(|e| host.ends_with(e))
        }
    };
    if nah {
        Ok(())
    } else {
        Err(format!(
            "  FIX   DECUMA_PUBLIC_URL={url} is plain http on an address outside this machine and the home network: passwords and sessions would cross the internet unencrypted. Put an HTTPS reverse proxy in front and set DECUMA_PUBLIC_URL=https://{host}, or use an address of the home network (https://decuma.de/en/docs/self-hosting)."
        ))
    }
}

/// Makes and prints a one-time link only when standard output is a terminal; otherwise makes
/// nothing and says which command to run in one. In a log the link would let whoever reads it in.
pub async fn nur_ins_terminal<F>(terminal: bool, befehl: &str, machen: F) -> anyhow::Result<Result<String, String>>
where
    F: AsyncFnOnce() -> anyhow::Result<String>,
{
    if !terminal {
        return Ok(Err(format!(
            "No link was made, because this output is not a terminal: a log must not hold a link that lets someone in. Run this in a terminal:\n  {befehl}"
        )));
    }
    Ok(Ok(machen().await?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_http_only_on_this_machine_and_the_home_network() {
        for ok in [
            "https://decuma.example.com",
            "http://127.0.0.1:8080",
            "http://localhost:8080",
            "http://192.168.1.20:8080",
            "http://10.0.0.5",
            "http://[::1]:8080",
            "http://[fd00::5]:8080",
            "http://nas.fritz.box",
            "http://decuma.local:8080/",
        ] {
            assert_eq!(adresse_pruefen(ok), Ok(()), "{ok}");
        }
        for nein in ["http://203.0.113.7:8080", "http://decuma.example.com", "ftp://x"] {
            assert!(adresse_pruefen(nein).unwrap_err().starts_with("  FIX   "), "{nein}");
        }
    }

    #[tokio::test]
    async fn a_one_time_link_is_made_and_printed_only_for_a_terminal() {
        let befehl = "docker compose exec decuma decuma setup-link";
        let aus = nur_ins_terminal(false, befehl, async || -> anyhow::Result<String> {
            panic!("no link is made without a terminal")
        })
        .await
        .unwrap()
        .unwrap_err();
        assert!(aus.contains(befehl) && !aus.contains("code="));
        let an = nur_ins_terminal(true, befehl, async || {
            Ok("Link http://x/#/einrichtung?code=A".to_string())
        })
        .await
        .unwrap();
        assert_eq!(an, Ok("Link http://x/#/einrichtung?code=A".to_string()));
    }
}
