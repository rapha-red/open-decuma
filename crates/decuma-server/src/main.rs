use std::process::ExitCode;

#[tokio::main]
async fn main() -> ExitCode {
    // The commands that print a one-time link print nothing else (ADR 0036).
    let link = matches!(
        std::env::args().nth(1).as_deref(),
        Some("einrichtungslink" | "zugang-zuruecksetzen")
    );
    if !link {
        tracing_subscriber::fmt().with_writer(std::io::stderr).init();
    }
    match decuma_server::run(&decuma_server::Open).await {
        Ok(code) => ExitCode::from(code),
        Err(e) => {
            eprintln!("error: {e:#}");
            ExitCode::FAILURE
        }
    }
}
