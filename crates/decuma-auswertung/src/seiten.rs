//! Seiten und Funktionen of the search: the register `seiten.toml`, matched without a database.
//! A term matches a query in one of four tiers: 0 the whole term, 1 a prefix of the term, 2 every
//! word of the query starts a word of the term, 3 the same with typing errors (trigram similarity,
//! the measure of pg_trgm). Umlauts fold to their two-letter spelling, case and punctuation do not
//! count.

use serde::Deserialize;
use std::collections::BTreeSet;
use std::sync::LazyLock;

#[derive(Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct Seite {
    pub href: String,
    pub de: String,
    pub en: String,
    #[serde(default)]
    pub terms: Vec<String>,
    #[serde(default)]
    pub needs: Option<String>,
    #[serde(default)]
    pub command: Option<String>,
    /// The query the screen reads: the page is a hit only for a caller who may run it.
    #[serde(default)]
    pub query: Option<String>,
}

#[derive(Deserialize)]
struct Register {
    page: Vec<Seite>,
}

pub static REGISTER: LazyLock<Vec<Seite>> = LazyLock::new(|| {
    toml::from_str::<Register>(include_str!("seiten.toml"))
        .expect("seiten.toml")
        .page
});

/// Lower case, umlauts folded, every character but a letter, a digit or `&` a space.
pub fn normal(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars().flat_map(char::to_lowercase) {
        match c {
            'ä' => o.push_str("ae"),
            'ö' => o.push_str("oe"),
            'ü' => o.push_str("ue"),
            'ß' => o.push_str("ss"),
            c if c.is_alphanumeric() || c == '&' => o.push(c),
            _ => o.push(' '),
        }
    }
    o.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn trigramme(w: &str) -> BTreeSet<[char; 3]> {
    let c: Vec<char> = format!("  {w} ").chars().collect();
    c.windows(3).map(|x| [x[0], x[1], x[2]]).collect()
}

/// The similarity of two words as pg_trgm computes it: shared trigrams over all trigrams.
pub fn aehnlich(a: &str, b: &str) -> f32 {
    let (x, y) = (trigramme(a), trigramme(b));
    x.intersection(&y).count() as f32 / x.union(&y).count() as f32
}

/// The tier of `term` for the normalized query `q`, and for tier 3 the weakest similarity.
fn stufe(q: &str, term: &str) -> Option<(u8, f32)> {
    let t = normal(term);
    if t == q {
        return Some((0, 1.0));
    }
    if t.starts_with(q) {
        return Some((1, 1.0));
    }
    let woerter: Vec<&str> = t.split(' ').collect();
    let mut schwach = 1.0f32;
    for w in q.split(' ') {
        if woerter.iter().any(|x| x.starts_with(w)) {
            continue;
        }
        // A typing error only in a word of four letters or more: short ones match too much.
        let best = woerter.iter().map(|x| aehnlich(w, x)).fold(0.0, f32::max);
        if w.chars().count() < 4 || best < 0.5 {
            return None;
        }
        schwach = schwach.min(best);
    }
    Some(if schwach < 1.0 { (3, schwach) } else { (2, 1.0) })
}

/// The entries matching `text`, best first: tier, then similarity, then register order. `hat`
/// answers a `needs` condition.
pub fn suchen(text: &str, hat: impl Fn(&str) -> bool) -> Vec<(u8, &'static Seite)> {
    let q = normal(text);
    if q.is_empty() {
        return vec![];
    }
    let mut r: Vec<(u8, f32, usize, &'static Seite)> = REGISTER
        .iter()
        .enumerate()
        .filter(|(_, s)| s.needs.as_deref().is_none_or(&hat))
        .filter_map(|(i, s)| {
            [&s.de, &s.en]
                .into_iter()
                .chain(&s.terms)
                .filter_map(|t| stufe(&q, t))
                .min_by(|a, b| a.0.cmp(&b.0).then(b.1.total_cmp(&a.1)))
                .map(|(st, sim)| (st, sim, i, s))
        })
        .collect();
    r.sort_by(|a, b| a.0.cmp(&b.0).then(b.1.total_cmp(&a.1)).then(a.2.cmp(&b.2)));
    r.into_iter().map(|(st, _, _, s)| (st, s)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn similarity_as_pg_trgm() {
        // pg_trgm: similarity('mahnugen', 'mahnungen') = 7 / 12
        assert!((aehnlich("mahnugen", "mahnungen") - 7.0 / 12.0).abs() < 1e-6);
        assert_eq!(normal("Gewinn- und Verlustrechnung"), "gewinn und verlustrechnung");
        assert_eq!(
            normal("Lohnsteuer-Anmeldung Übersicht"),
            "lohnsteuer anmeldung uebersicht"
        );
    }
}
