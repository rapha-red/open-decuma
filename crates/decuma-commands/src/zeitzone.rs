//! The one rule for dates: every date the law or a person means (a Belegdatum, "Gilt ab",
//! "today", a Frist, the bounds of a Meldezeitraum) is a calendar day in the time zone of the
//! installation, taken from the injected clock, never the UTC day. Timestamps (the Command-Log)
//! stay UTC.

use chrono::{DateTime, NaiveDate, TimeZone, Utc};

/// The time zone of the installation (`DECUMA_TIME_ZONE`, default Europe/Berlin), as a service.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Zeitzone(pub chrono_tz::Tz);

impl Default for Zeitzone {
    fn default() -> Self {
        Self(chrono_tz::Europe::Berlin)
    }
}

impl Zeitzone {
    /// From `DECUMA_TIME_ZONE` (an IANA name); an unknown name is an error that stops the start.
    pub fn from_env() -> Result<Self, String> {
        match std::env::var("DECUMA_TIME_ZONE").ok().filter(|v| !v.trim().is_empty()) {
            None => Ok(Self::default()),
            Some(name) => Self::parse(&name),
        }
    }
    pub fn parse(name: &str) -> Result<Self, String> {
        name.trim()
            .parse()
            .map(Self)
            .map_err(|_| format!("DECUMA_TIME_ZONE: {name:?} is no IANA time zone name (for example Europe/Berlin)"))
    }
    /// The calendar day of an instant in this zone.
    pub fn tag(self, at: DateTime<Utc>) -> NaiveDate {
        at.with_timezone(&self.0).date_naive()
    }
    /// The instants that bound a calendar day in this zone: [start, end).
    pub fn grenzen(self, tag: NaiveDate) -> (DateTime<Utc>, DateTime<Utc>) {
        let beginn = |d: NaiveDate| {
            let midnight = d.and_hms_opt(0, 0, 0).expect("midnight exists");
            // A zone may skip midnight at a change of offset; the day then starts at its first instant.
            self.0
                .from_local_datetime(&midnight)
                .earliest()
                .unwrap_or_else(|| self.0.from_utc_datetime(&midnight))
                .with_timezone(&Utc)
        };
        (beginn(tag), beginn(tag.succ_opt().expect("date in range")))
    }
}

#[cfg(test)]
mod tests {
    use super::Zeitzone;

    #[test]
    fn the_day_flips_at_local_midnight_not_utc_midnight() {
        let z = Zeitzone::default();
        let t = |s: &str| s.parse().unwrap();
        // Summer time since 2026-03-29: 23:30 and 00:30 in Berlin are 21:30 and 22:30 UTC.
        assert_eq!(z.tag(t("2026-03-31T21:30:00Z")).to_string(), "2026-03-31");
        assert_eq!(z.tag(t("2026-03-31T22:30:00Z")).to_string(), "2026-04-01");
        let (von, bis) = z.grenzen("2026-04-01".parse().unwrap());
        assert_eq!(
            (von.to_rfc3339(), bis.to_rfc3339()),
            (
                "2026-03-31T22:00:00+00:00".to_string(),
                "2026-04-01T22:00:00+00:00".to_string()
            )
        );
        assert!(Zeitzone::parse("Europe/Atlantis").is_err());
    }
}
