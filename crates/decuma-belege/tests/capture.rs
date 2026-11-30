//! The case catalog of guided capture (tests/cases/capture/quality.toml): each synthetic capture
//! through the preparation and the quality gate with the default limits; and the time per page.

use decuma_belege::prepare::{Limits, prepare};
use decuma_belege::synthetic::Capture;
use serde::Deserialize;

#[derive(Deserialize)]
struct Datei {
    fall: Vec<Fall>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Fall {
    id: String,
    #[allow(dead_code)]
    titel: String,
    #[allow(dead_code)]
    klasse: String,
    gegeben: Gegeben,
    erwartet: Erwartet,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Gegeben {
    seiten: Vec<Capture>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Erwartet {
    angenommen: bool,
    problem: Option<String>,
    seite: Option<usize>,
    orientation: Option<String>,
    seiten: Option<usize>,
    seitenverhaeltnis: Option<f32>,
}

#[test]
fn capture_cases() {
    let pfad = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/cases/capture/quality.toml");
    let d: Datei = toml::from_str(&std::fs::read_to_string(pfad).unwrap()).unwrap();
    let limits = Limits::default();
    let mut failed = vec![];
    for f in &d.fall {
        let prepared: Vec<_> = f
            .gegeben
            .seiten
            .iter()
            .map(|c| prepare(&c.bytes()).unwrap_or_else(|q| panic!("{}: not decoded {q:?}", f.id)))
            .collect();
        let verdict = limits.check_pages(prepared.iter().map(|p| &p.quality));
        let e = &f.erwartet;
        let ok = match verdict {
            Some((i, p)) => {
                !e.angenommen
                    && e.problem.as_deref() == Some(serde_json::to_value(p).unwrap().as_str().unwrap())
                    && e.seite == Some(i + 1)
            }
            None => {
                e.angenommen
                    && e.seiten == Some(prepared.len())
                    && prepared.iter().all(|p| {
                        let o = if p.width > p.height { "landscape" } else { "portrait" };
                        let r = p.width as f32 / p.height as f32;
                        e.orientation.as_deref() == Some(o)
                            && e.seitenverhaeltnis.is_some_and(|x| (r / x - 1.0).abs() < 0.015)
                    })
            }
        };
        // CAPTURE_VERBOSE=1 prints every measurement, for tuning the limits.
        let q: Vec<_> = prepared.iter().map(|p| (&p.quality, p.width, p.height)).collect();
        let line = format!("{}: verdict {verdict:?}, measured {q:?}", f.id);
        if std::env::var("CAPTURE_VERBOSE").is_ok() {
            println!("{line}");
        }
        if !ok {
            failed.push(line);
        }
    }
    println!(
        "capture cases: {} passed, {} failed",
        d.fall.len() - failed.len(),
        failed.len()
    );
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

/// Acceptance: preparation under two seconds per page, for a 12 megapixel phone photo.
/// Wall clock, so outside the gate.
#[test]
#[ignore = "wall clock on an idle machine: scripts/test.sh timing"]
fn twelve_megapixels_under_two_seconds() {
    let c = Capture {
        width: 3000,
        height: 4000,
        angle: 5.0,
        scale: 0.8,
        ..Default::default()
    };
    let bytes = c.bytes();
    let t = std::time::Instant::now();
    let p = prepare(&bytes).unwrap_or_else(|q| panic!("not decoded {q:?}"));
    let took = t.elapsed();
    println!("prepared 3000x4000 in {took:?}");
    assert!(Limits::default().check(&p.quality).is_none(), "{:?}", p.quality);
    assert!(took.as_secs_f32() < 2.0, "{took:?}");
}

/// The same bytes give the same prepared bytes (the content hash is stable).
#[test]
fn deterministic() {
    let b = Capture {
        angle: 3.0,
        ..Default::default()
    }
    .bytes();
    assert_eq!(prepare(&b).ok().unwrap().bytes, prepare(&b).ok().unwrap().bytes);
}
