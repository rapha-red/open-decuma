// The web app is embedded from app/dist (built by `npm run build` in app/; cargo never runs
// Node). Without a build the binary serves a one-line placeholder, unless DECUMA_REQUIRE_APP=1
// (CI after building the app), where a missing build stops the build with one message.
use std::path::PathBuf;

fn main() {
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("set by cargo"));
    let app = manifest.join("../../app");
    let dist = app.join("dist");
    println!("cargo:rerun-if-env-changed=DECUMA_REQUIRE_APP");
    // Watches all of app/, so a new build of the app is picked up. While app/ does not exist,
    // cargo reruns this script on every build (a missing path counts as changed).
    println!("cargo:rerun-if-changed={}", app.display());
    let dir = if dist.join("index.html").is_file() {
        dist
    } else {
        if std::env::var("DECUMA_REQUIRE_APP").as_deref() == Ok("1") {
            panic!("app/dist/index.html is missing: build the app first (cd app && npm ci && npm run build)");
        }
        let empty = PathBuf::from(std::env::var("OUT_DIR").expect("set by cargo")).join("app-placeholder");
        std::fs::create_dir_all(&empty).expect("OUT_DIR is writable");
        empty
    };
    println!("cargo:rustc-env=DECUMA_APP_DIST={}", dir.display());
}
