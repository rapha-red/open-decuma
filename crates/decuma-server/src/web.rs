//! The web app, embedded at compile time from `app/dist` (see build.rs) and served at `/`.
//! Hash routes need no server-side fallback: a path is a file or 404, except `/bank/callback`,
//! where a bank sends the account holder back (ADR 0058): it serves the app, which reads the query.

use axum::http::{Method, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use include_dir::{Dir, include_dir};

static APP: Dir<'static> = include_dir!("$DECUMA_APP_DIST");

/// Only the instance itself: no third-party script, style, font or tracker.
const CSP: &str = "default-src 'self'; img-src 'self' data: blob:; frame-src 'self' blob:; style-src 'self' 'unsafe-inline'; frame-ancestors 'none'; base-uri 'none'";

const PLATZHALTER: &str = "<!doctype html><html lang=\"en\"><meta charset=\"utf-8\"><title>Decuma</title><p>This binary was built without the web app (app/dist); the API is at /v1/openapi.json.</p></html>\n";

fn medientyp(pfad: &str) -> &'static str {
    match pfad.rsplit('.').next().unwrap_or_default() {
        "html" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" => "application/json",
        "webmanifest" => "application/manifest+json",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "ico" => "image/x-icon",
        "woff2" => "font/woff2",
        "txt" => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

/// The fallback of the router: a file of the app, the placeholder, or 404.
pub async fn datei(method: Method, uri: Uri) -> Response {
    if method != Method::GET && method != Method::HEAD {
        return StatusCode::NOT_FOUND.into_response();
    }
    let pfad = match uri.path().trim_start_matches('/') {
        "" | "bank/callback" => "index.html",
        p => p,
    };
    let (inhalt, typ): (&'static [u8], &str) = match APP.get_file(pfad) {
        Some(f) => (f.contents(), medientyp(pfad)),
        None if pfad == "index.html" => (PLATZHALTER.as_bytes(), "text/html; charset=utf-8"),
        None => return StatusCode::NOT_FOUND.into_response(),
    };
    // Vite names the files under assets/ by their hash; everything else is checked each time.
    let cache = if pfad.starts_with("assets/") {
        "public, max-age=31536000, immutable"
    } else {
        "no-cache"
    };
    (
        [
            (header::CONTENT_TYPE, typ),
            (header::CONTENT_SECURITY_POLICY, CSP),
            (header::CACHE_CONTROL, cache),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
            // The page at /bank/callback carries code and state in its query: asset requests must not repeat it.
            (header::REFERRER_POLICY, "no-referrer"),
        ],
        inhalt,
    )
        .into_response()
}
