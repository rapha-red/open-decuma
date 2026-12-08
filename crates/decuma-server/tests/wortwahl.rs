//! Guard of the wording (owner decisions D-262 and of 2026-11-25): no user- or agent-facing text
//! sends the person to a "Steuerberater" or exposes the internal verification state. Scans the
//! string literals of the server (crates/*/src, without test modules) and the strings of the app.
//! Allowed: the Beruf of a Berater, and a quoted legal term that is listed here.

use std::path::{Path, PathBuf};

const VERBOTEN: [&str; 9] = [
    "Steuerberater",
    "Steuerberatung",
    "nicht verifiziert",
    "nicht amtlich belegt",
    "Verifikationsstatus",
    "StB-Frage",
    "vorläufig",
    "kb/",
    " kb ",
];

/// Quoted terms of the law that contain a forbidden word.
// Quoted law, the public address of the published knowledge base (a link, not a verification state), and
// the title of a published document (self-service without one, the opposite of sending a person there).
const ZITATE: [&str; 4] = [
    "vorläufiger Insolvenzverwalter",
    "vorläufigen Insolvenzverwalter",
    "https://decuma.de/kb/",
    "Buchführung und Steuererklärungen ohne Steuerberater",
];

fn dateien(dir: &Path, endungen: &[&str], out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let p = e.path();
        if p.is_dir() {
            if !p.ends_with("node_modules") {
                dateien(&p, endungen, out);
            }
        } else if p.extension().is_some_and(|x| endungen.iter().any(|e| x == *e))
            && !p.to_string_lossy().ends_with(".gen.ts")
        {
            out.push(p);
        }
    }
}

fn at(c: &[char], i: usize) -> char {
    c.get(i).copied().unwrap_or('\0')
}

/// The string literals of a source text with their line, outside comments; a Rust file stops at
/// its test module.
fn literale(src: &str, rust: bool) -> Vec<(usize, String)> {
    let src = match src.find("#[cfg(test)]") {
        Some(i) if rust => &src[..i],
        _ => src,
    };
    let c: Vec<char> = src.chars().collect();
    let (mut i, mut zeile, mut out) = (0, 1, vec![]);
    while i < c.len() {
        match c[i] {
            '\n' => zeile += 1,
            '/' if at(&c, i + 1) == '/' => {
                while i < c.len() && c[i] != '\n' {
                    i += 1;
                }
                continue;
            }
            '/' if at(&c, i + 1) == '*' => {
                i += 2;
                while i < c.len() && !(c[i] == '*' && at(&c, i + 1) == '/') {
                    zeile += usize::from(c[i] == '\n');
                    i += 1;
                }
                i += 2;
                continue;
            }
            '\'' if rust && at(&c, i + 2) == '\'' => i += 2,
            '\'' if rust && at(&c, i + 1) == '\\' && at(&c, i + 3) == '\'' => i += 3,
            q @ ('"' | '\'' | '`') if q == '"' || !rust => {
                let (start, mut s) = (zeile, String::new());
                i += 1;
                while i < c.len() && c[i] != q {
                    if c[i] == '\\' {
                        i += 1;
                    }
                    if i < c.len() {
                        zeile += usize::from(c[i] == '\n');
                        s.push(c[i]);
                    }
                    i += 1;
                }
                out.push((start, s));
            }
            _ => {}
        }
        i += 1;
    }
    out
}

#[test]
fn no_forbidden_word_in_user_facing_text() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut rs = vec![];
    dateien(&root.join("crates"), &["rs"], &mut rs);
    rs.retain(|p| p.components().any(|c| c.as_os_str() == "src"));
    let mut app = vec![];
    dateien(&root.join("app/src"), &["ts", "svelte"], &mut app);
    let mut funde = vec![];
    let mut n = 0;
    for (p, rust) in rs.iter().map(|p| (p, true)).chain(app.iter().map(|p| (p, false))) {
        let src = std::fs::read_to_string(p).unwrap();
        for (z, s) in literale(&src, rust) {
            n += 1;
            let mut s = s;
            for q in ZITATE {
                s = s.replace(q, "");
            }
            // A path of the public site (the generated link list kb-veroeffentlicht.ts) is that address too.
            if let Some(r) = s.strip_prefix("/kb/") {
                s = r.to_string();
            }
            for w in VERBOTEN {
                // The Beruf of a Berater (the enum variant, its key and its label) is allowed.
                let beruf = w == "Steuerberater"
                    && (s == "steuerberater" || s == "Steuerberater:in" || s.starts_with("Steuerberater:in ("));
                if s.contains(w) && !beruf {
                    funde.push(format!(
                        "{}:{z}: {w}: {}",
                        p.strip_prefix(&root).unwrap_or(p).display(),
                        s.chars().take(120).collect::<String>()
                    ));
                }
            }
        }
    }
    assert!(n > 5000, "the scan read too few strings ({n}): the paths moved");
    assert!(
        funde.is_empty(),
        "{} forbidden words:\n{}",
        funde.len(),
        funde.join("\n")
    );
}

#[test]
fn the_scanner_finds_a_literal_and_skips_comments() {
    let l = literale(
        "// \"Steuerberater\"\nlet x = '\"'; f(\"a \\\" Steuerberater\");\n#[cfg(test)]\n\"vorläufig\"",
        true,
    );
    assert_eq!(l, vec![(2, "a \" Steuerberater".to_string())]);
}
