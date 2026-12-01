//! Lint of the sources: every refusal a person can meet carries its German text (`.de(` and, where it
//! names a next step, `.next_de(`), so a German caller never gets an English sentence. Serde refusals
//! are covered generically by `decuma_commands::aus_serde`. Internal errors and test code are exempt.

use std::path::Path;

/// The index after the string literal that starts at `i`.
fn skip_str(s: &[u8], mut i: usize) -> usize {
    i += 1;
    while s[i] != b'"' {
        if s[i] == b'\\' {
            i += 1;
        }
        i += 1;
    }
    i + 1
}

/// The index after the parenthesis that closes the one at `i`.
fn balanced(s: &[u8], mut i: usize) -> Option<usize> {
    let mut d = 0;
    while i < s.len() {
        match s[i] {
            b'"' => {
                i = skip_str(s, i);
                continue;
            }
            b'\'' if s.get(i + 2) == Some(&b'\'') => {
                i += 3;
                continue;
            }
            b'(' => d += 1,
            b')' => {
                d -= 1;
                if d == 0 {
                    return Some(i + 1);
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

fn sources(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() {
            sources(&p, out);
        } else if p.extension().is_some_and(|x| x == "rs") {
            out.push(p);
        }
    }
}

#[test]
fn every_refusal_a_person_can_meet_has_a_german_text() {
    let mut files = vec![];
    for c in std::fs::read_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("..")).unwrap() {
        let src = c.unwrap().path().join("src");
        if src.is_dir() {
            sources(&src, &mut files);
        }
    }
    let mut missing = vec![];
    for f in files {
        let text = std::fs::read_to_string(&f).unwrap();
        let text = text.split("#[cfg(test)]").next().unwrap();
        let s = text.as_bytes();
        let mut from = 0;
        while let Some(at) = text[from..].find("Error::new(") {
            let start = from + at;
            from = start + 1;
            let open = start + "Error::new".len();
            let Some(mut end) = balanced(s, open) else { continue };
            let first = text[open + 1..end].trim_start();
            // Only a refusal with a Code of the Command layer; Internal is for the operator, not a person.
            if !first.starts_with("Code::") || first.starts_with("Code::Internal") {
                continue;
            }
            while let Some(rest) = text[end..].trim_start().strip_prefix('.') {
                let skipped = text[end..].len() - rest.len();
                let Some(p) = rest.find('(') else { break };
                if !rest[..p].chars().all(|c| c.is_alphanumeric() || c == '_') {
                    break;
                }
                match balanced(s, end + skipped + p) {
                    Some(e) => end = e,
                    None => break,
                }
            }
            let expr = &text[start..end];
            let line = text[..start].matches('\n').count() + 1;
            if !expr.contains(".de(") {
                missing.push(format!("{}:{line} no .de(", f.display()));
            } else if expr.contains(".next(") && !expr.contains(".next_de(") {
                missing.push(format!("{}:{line} .next( without .next_de(", f.display()));
            }
        }
    }
    assert!(
        missing.is_empty(),
        "refusals without German text:\n{}",
        missing.join("\n")
    );
}

/// A serde refusal reads in German whatever its message, and keeps the English message for agents.
#[test]
fn serde_refusals_get_a_german_sentence_generically() {
    #[derive(serde::Deserialize, Debug)]
    #[serde(deny_unknown_fields)]
    #[allow(dead_code)]
    struct P {
        betrag: decuma_core::Betrag,
    }
    for v in [
        serde_json::json!({}),
        serde_json::json!({ "amount": "abc" }),
        serde_json::json!({ "amount": "1", "x": 1 }),
    ] {
        let e = decuma_commands::aus_serde(serde_json::from_value::<P>(v).unwrap_err());
        let de = e.detail(decuma_commands::Sprache::De);
        assert_ne!(de, e.detail(decuma_commands::Sprache::En), "{de}");
        assert!(
            !de.contains("missing field") && !de.contains("invalid") && !de.contains("unknown field"),
            "{de}"
        );
    }
    // A value refused is not sent back whole: an object sent as text, a file in it included.
    let text = format!("{{\"content\": \"{}, expected one of x\"}}", "é".repeat(5_000));
    let e = decuma_commands::aus_serde(serde_json::from_value::<P>(serde_json::json!(text)).unwrap_err());
    let en = e.detail(decuma_commands::Sprache::En);
    let unknown = serde_json::json!({ "x".repeat(5_000): 1 });
    #[derive(serde::Deserialize, Debug)]
    #[serde(deny_unknown_fields)]
    struct Empty {}
    for u in [
        serde_json::from_value::<P>(unknown.clone()).unwrap_err(),
        serde_json::from_value::<Empty>(unknown).unwrap_err(),
    ] {
        let u = decuma_commands::aus_serde(u);
        let de = u.detail(decuma_commands::Sprache::De);
        assert!(u.detail(decuma_commands::Sprache::En).len() < 250, "{u:?}");
        assert!(de.contains("xxx…“") && !de.contains("expected"), "{de}");
    }
    assert!(en.len() < 250 && en.ends_with("expected struct P"), "{en}");
    let next = e.next_step(decuma_commands::Sprache::En);
    assert!(next.contains("JSON itself"), "{next}");
}
