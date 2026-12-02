//! deploy/setup.sh without Docker (`--ohne-start`): the answers of the flags land in .env, mode
//! 0600, the lines it does not own stay, and a second run keeps the passwords (ADR 0036).

use std::os::unix::fs::PermissionsExt;
use std::process::Command;

fn run(dir: &std::path::Path, args: &[&str]) -> String {
    let out = Command::new("sh")
        .arg(dir.join("deploy/setup.sh"))
        .args(["--ja", "--ohne-start"])
        .args(args)
        .env("AWS_SECRET_ACCESS_KEY", "muster-geheim") // leakguard: allow
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout).to_string() + &String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{text}");
    std::fs::read_to_string(dir.join(".env")).unwrap()
}

fn value<'a>(env: &'a str, name: &str) -> Option<&'a str> {
    env.lines().find_map(|l| l.strip_prefix(&format!("{name}=")))
}

#[test]
fn setup_writes_env_keeps_foreign_lines_and_passwords() {
    let dir = std::env::temp_dir().join(format!("decuma-setup-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("deploy")).unwrap();
    std::fs::copy(
        concat!(env!("CARGO_MANIFEST_DIR"), "/../../deploy/setup.sh"),
        dir.join("deploy/setup.sh"),
    )
    .unwrap();
    std::fs::write(dir.join("compose.yaml"), "services: {}\n").unwrap();
    std::fs::write(
        dir.join(".env"),
        "# mine\nDECUMA_FLAGS=eric\nDECUMA_TIME_ZONE=Europe/Vienna\n",
    )
    .unwrap();

    let env = run(
        &dir,
        &[
            "--zugang",
            "heimnetz",
            "--adresse",
            "192.168.1.20",
            "--port",
            "8090",
            "--ablage",
            "s3",
            "--s3-bucket",
            "belege",
            "--s3-key",
            "muster-key",
            "--email",
            "belege.example.com",
        ],
    );
    assert_eq!(
        std::fs::metadata(dir.join(".env")).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert!(env.starts_with("# mine\nDECUMA_FLAGS=eric\n"), "{env}");
    assert_eq!(value(&env, "DECUMA_PUBLIC_URL"), Some("http://192.168.1.20:8090"));
    assert_eq!(value(&env, "DECUMA_BIND"), Some("0.0.0.0"));
    assert_eq!(
        value(&env, "DECUMA_TIME_ZONE"),
        Some("Europe/Vienna"),
        "an earlier answer is the default"
    );
    assert_eq!(value(&env, "DECUMA_STORAGE"), Some("s3://belege"));
    assert_eq!(value(&env, "AWS_SECRET_ACCESS_KEY"), Some("muster-geheim"));
    assert!(value(&env, "DECUMA_SMTP_HOST").is_none(), "skip is the default");
    let projekt = format!("decuma-setup-{}", std::process::id());
    assert_eq!(
        value(&env, "COMPOSE_PROJECT_NAME"),
        Some(projekt.as_str()),
        "the folder name"
    );
    assert_eq!(
        (
            value(&env, "DECUMA_EMAIL_DOMAIN"),
            value(&env, "DECUMA_EMAIL_INBOUND"),
            value(&env, "DECUMA_EMAIL_PORT"),
            value(&env, "COMPOSE_FILE")
        ),
        (
            Some("belege.example.com"),
            Some("0.0.0.0:2525"),
            Some("25"),
            Some("compose.yaml:deploy/compose.email.yaml")
        )
    );
    let pw = value(&env, "POSTGRES_PASSWORD").unwrap().to_string();
    assert_eq!(pw.len(), 48);
    assert_ne!(value(&env, "DECUMA_APP_PASSWORD"), Some(pw.as_str()));
    let schluessel = value(&env, "DECUMA_SECRET_KEY").unwrap().to_string();
    assert_eq!(schluessel.len(), 43, "32 bytes, base64url without padding");

    let env = run(&dir, &["--zugang", "lokal", "--ablage", "ordner", "--email", "skip"]);
    assert_eq!(value(&env, "COMPOSE_PROJECT_NAME"), Some(projekt.as_str()), "kept");
    assert!(value(&env, "COMPOSE_FILE").is_none() && value(&env, "DECUMA_EMAIL_INBOUND").is_none());
    assert_eq!(
        value(&env, "POSTGRES_PASSWORD"),
        Some(pw.as_str()),
        "a re-run keeps the passwords"
    );
    assert_eq!(value(&env, "DECUMA_PUBLIC_URL"), Some("http://127.0.0.1:8090"));
    assert!(value(&env, "AWS_SECRET_ACCESS_KEY").is_none() && value(&env, "DECUMA_STORAGE").is_none());
    assert_eq!(value(&env, "DECUMA_FLAGS"), Some("eric"));
    // Behind the documented proxy the instance sees Docker's gateway: it must trust it, or every
    // caller is one source for the sign-in limits.
    // Its network has a fixed subnet, and only its gateway (where the proxy's connections come
    // from) is trusted.
    let env = run(&dir, &["--zugang", "domain", "--domain", "decuma.example.com"]);
    assert_eq!(
        (value(&env, "DECUMA_TRUSTED_PROXIES"), value(&env, "COMPOSE_FILE")),
        (Some("172.30.80.1"), Some("compose.yaml:deploy/compose.domain.yaml"))
    );
    std::fs::remove_dir_all(&dir).unwrap();
}
