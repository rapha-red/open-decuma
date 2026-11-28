//! Wissen of the search: an index over a published knowledge base, a directory of Markdown
//! documents (`DECUMA_KNOWLEDGE_DIR`), split at its headings of level 2 and 3. The server builds it
//! when it starts; without the setting the index is empty. A document marked `status: draft` in its
//! front matter is not published and stays out, as does a section headed "Offene Punkte", "Offen"
//! or "StB-Frage" at any level (internal notes); a symbolic link is not followed.

use std::path::Path;

use sqlx::PgPool;

#[derive(Debug, PartialEq)]
pub struct Abschnitt {
    /// The document's path below the directory, without `.md`.
    pub pfad: String,
    pub titel: String,
    pub ueberschrift: String,
    pub anker: String,
    pub text: String,
}

/// The anchor of a heading as Markdown renderers write it: lower case, spaces to hyphens, other
/// punctuation dropped.
pub fn anker(h: &str) -> String {
    h.chars()
        .flat_map(char::to_lowercase)
        .filter_map(|c| match c {
            ' ' => Some('-'),
            c if c.is_alphanumeric() || c == '-' || c == '_' => Some(c),
            _ => None,
        })
        .collect()
}

/// The sections of one document; none for a draft.
pub fn zerlegen(pfad: &str, md: &str) -> Vec<Abschnitt> {
    let (kopf, rumpf) = match md.strip_prefix("---\n").and_then(|r| r.split_once("\n---")) {
        Some((k, r)) => (k, r),
        None => ("", md),
    };
    let feld = |n: &str| {
        kopf.lines().find_map(|l| {
            l.strip_prefix(n)?
                .strip_prefix(':')
                .map(|v| v.trim().trim_matches('"').to_string())
        })
    };
    if feld("status").as_deref() == Some("draft") {
        return vec![];
    }
    let mut titel = feld("title").unwrap_or_default();
    let mut aus = vec![];
    let mut aktuell: Option<(String, Vec<&str>)> = None;
    // The level of an internal section being skipped, until a heading of that level or above.
    let mut intern: Option<usize> = None;
    let fertig = |a: Option<(String, Vec<&str>)>, titel: &str, aus: &mut Vec<Abschnitt>| {
        if let Some((h, z)) = a {
            let text = z.join("\n").trim().to_string();
            if !text.is_empty() {
                aus.push(Abschnitt {
                    pfad: pfad.into(),
                    titel: titel.into(),
                    anker: anker(&h),
                    ueberschrift: h,
                    text,
                });
            }
        }
    };
    for l in rumpf.lines() {
        let ebene = l.bytes().take_while(|b| *b == b'#').count();
        let kopf = (1..=6).contains(&ebene) && l[ebene..].starts_with(' ');
        if kopf && intern.is_some_and(|i| ebene > i) {
            continue;
        }
        if kopf {
            intern = None;
            let h = l[ebene..].trim();
            if ebene == 1 {
                if titel.is_empty() {
                    titel = h.into();
                }
                continue;
            }
            // Internal headings, matched in lower case (any spelling of the case).
            let k = h.to_lowercase();
            if k == "offen" || k.starts_with("offene punkte") || k.starts_with("stb-frage") {
                intern = Some(ebene);
                if ebene <= 3 {
                    fertig(aktuell.take(), &titel, &mut aus);
                }
                continue;
            }
            if ebene <= 3 {
                fertig(aktuell.take(), &titel, &mut aus);
                aktuell = Some((h.into(), vec![]));
                continue;
            }
        }
        if intern.is_none()
            && let Some((_, z)) = aktuell.as_mut()
        {
            z.push(l);
        }
    }
    fertig(aktuell, &titel, &mut aus);
    aus
}

/// Every section below `dir` (recursively; `index.md` and `log.md` are lists, not documents).
pub fn lesen(dir: &Path) -> std::io::Result<Vec<Abschnitt>> {
    let mut aus = vec![];
    let mut offen = vec![dir.to_path_buf()];
    while let Some(d) = offen.pop() {
        for e in std::fs::read_dir(&d)? {
            let e = e?;
            // The entry's own type: a symbolic link (to a directory or a file) is not followed.
            let art = e.file_type()?;
            let p = e.path();
            if art.is_symlink() {
                continue;
            }
            if art.is_dir() {
                offen.push(p);
            } else if p.extension().is_some_and(|x| x == "md")
                && !matches!(p.file_name().and_then(|n| n.to_str()), Some("index.md" | "log.md"))
            {
                let rel = p.strip_prefix(dir).unwrap_or(&p).with_extension("");
                let rel = rel.to_string_lossy().replace('\\', "/");
                aus.extend(zerlegen(&rel, &std::fs::read_to_string(&p)?));
            }
        }
    }
    aus.sort_by(|a, b| (&a.pfad, &a.anker).cmp(&(&b.pfad, &b.anker)));
    Ok(aus)
}

/// Replaces the index with the sections below `dir` (none without a directory); `url` is the
/// address the documents are published under (`DECUMA_KNOWLEDGE_URL`). Returns the sections.
pub async fn laden(
    pool: &PgPool,
    dir: Option<&Path>,
    url: &str,
) -> Result<usize, Box<dyn std::error::Error + Send + Sync>> {
    let abschnitte = match dir {
        Some(d) => lesen(d)?,
        None => vec![],
    };
    let mut tx = pool.begin().await?;
    sqlx::query("delete from knowledge_section").execute(&mut *tx).await?;
    sqlx::query("delete from knowledge_document").execute(&mut *tx).await?;
    for a in &abschnitte {
        sqlx::query(
            "insert into knowledge_section (path, anchor, heading, body) values ($1, $2, $3, $4)
             on conflict (path, anchor) do update set body = knowledge_section.body || E'\\n' || excluded.body",
        )
        .bind(&a.pfad)
        .bind(&a.anker)
        .bind(&a.ueberschrift)
        .bind(&a.text)
        .execute(&mut *tx)
        .await?;
    }
    let dokumente: std::collections::BTreeMap<&str, &str> =
        abschnitte.iter().map(|a| (a.pfad.as_str(), a.titel.as_str())).collect();
    // A document's own vector: a query must find all its words in one document (title, headings
    // and text); the section that matches them best is the hit.
    sqlx::query(
        "insert into knowledge_document (path, title, url, tsv)
         select s.path, t.title, $3 || '/' || s.path, setweight(to_tsvector('german', t.title), 'A')
                || to_tsvector('german', string_agg(s.heading || ' ' || s.body, ' ' order by s.anchor))
         from knowledge_section s join unnest($1::text[], $2::text[]) as t(path, title) on t.path = s.path
         group by s.path, t.title",
    )
    .bind(dokumente.keys().copied().collect::<Vec<_>>())
    .bind(dokumente.values().copied().collect::<Vec<_>>())
    .bind(url.trim_end_matches('/'))
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(abschnitte.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_at_headings_drafts_and_open_points_left_out() {
        let md = "---\ntitle: Muster-Dokument\nstatus: stable\n---\n\n# Muster-Dokument\n\nVorrede.\n\n## Ergebnis\n\nEins.\n\n#### StB-Frage\n\nIntern.\n\n### Grenze, § 1\n\nZwei.\n\n## Offene Punkte\n\nIntern.\n\n### Unterpunkt\n\nIntern.\n\n## Offen\n\nIntern.\n";
        let a = zerlegen("bereich/muster", md);
        assert_eq!(
            a.iter()
                .map(|x| (x.ueberschrift.as_str(), x.anker.as_str(), x.text.as_str()))
                .collect::<Vec<_>>(),
            [("Ergebnis", "ergebnis", "Eins."), ("Grenze, § 1", "grenze--1", "Zwei.")]
        );
        assert_eq!(a[0].titel, "Muster-Dokument");
        assert!(zerlegen("x", "---\nstatus: draft\n---\n## A\n\nb\n").is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn symbolic_links_are_not_followed() {
        let d = std::env::temp_dir().join(format!("decuma-wissen-{}", std::process::id()));
        let fremd = d.with_extension("fremd");
        for x in [&d, &fremd] {
            std::fs::create_dir_all(x).unwrap();
        }
        std::fs::write(d.join("eigen.md"), "## Eigen\n\nText.\n").unwrap();
        std::fs::write(fremd.join("fremd.md"), "## Fremd\n\nText.\n").unwrap();
        let _ = std::os::unix::fs::symlink(&fremd, d.join("link"));
        let _ = std::os::unix::fs::symlink(fremd.join("fremd.md"), d.join("datei.md"));
        let a = lesen(&d).unwrap();
        for x in [&d, &fremd] {
            std::fs::remove_dir_all(x).unwrap();
        }
        assert_eq!(a.iter().map(|x| x.pfad.as_str()).collect::<Vec<_>>(), ["eigen"]);
    }
}
